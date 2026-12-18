import MysyncCore
import SwiftUI

/// One line or one group of a search of the books. This is only the form,
/// in the shape the core reads (the web app's is app-web/src/books); what
/// a search finds is the core's to say.
final class BookQuery: Identifiable {
    let isGroup: Bool
    var op = "and"
    var not = false
    var field = "any"
    /// How a line that compares a number does it: eq, lt, gt, le or ge.
    var cmp = "eq"
    var value = ""
    var items: [BookQuery] = []

    private init(isGroup: Bool) {
        self.isGroup = isGroup
    }

    static func condition() -> BookQuery {
        BookQuery(isGroup: false)
    }

    static func group() -> BookQuery {
        let node = BookQuery(isGroup: true)
        node.items = [condition()]
        return node
    }

    init?(json: Any?) {
        guard let fields = json as? [String: Any], let kind = fields["kind"] as? String else { return nil }
        isGroup = kind == "group"
        not = fields["not"] as? Bool ?? false
        op = fields["op"] as? String ?? "and"
        field = fields["field"] as? String ?? "any"
        cmp = fields["cmp"] as? String ?? "eq"
        value = fields["value"] as? String ?? ""
        items = (fields["items"] as? [Any] ?? []).compactMap { BookQuery(json: $0) }
    }

    /// A search as it is stored. Nil for what is none: a search is a group.
    convenience init?(text: String?) {
        guard let data = text?.data(using: .utf8) else { return nil }
        self.init(json: try? JSONSerialization.jsonObject(with: data))
        if !isGroup { return nil }
    }

    /// Whether the line compares a number: a year, pages, stars, times read.
    var counts: Bool { countNames[field] != nil }

    private var fields: [String: Any] {
        if isGroup { return ["kind": "group", "op": op, "not": not, "items": items.map(\.fields)] }
        var fields: [String: Any] = ["kind": "cond", "field": field, "not": not, "value": value]
        if counts { fields["cmp"] = cmp }
        return fields
    }

    /// Written the same way every time, so that two of them can be compared.
    var json: String {
        let data = try? JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys])
        return String(data: data ?? Data(), encoding: .utf8) ?? "{}"
    }
}

/// The form a search of the books is put together on, with the books it
/// finds under it, and where it is kept under a name as a view.
struct BookSearchView: View {
    @ObservedObject var books: BooksModel
    /// The id of the view being changed; nil for a new search.
    let editing: String?
    /// Called with the id of the view the search was just kept as.
    let done: (String) -> Void

    @State private var root: BookQuery
    /// Only so that the form is drawn again after a change.
    @State private var revision = 0
    @State private var name: String
    /// The order the books found are shown in, and the view is kept with.
    @State private var order: BookOrder
    @State private var problem = ""
    @State private var confirmingDelete = false
    /// The view as the form found it, to tell what was changed here and
    /// what another device changed since; and its search as the form
    /// writes it.
    @State private var opened: SavedBookView?
    @State private var openedQuery: String
    /// What was last said to have been changed on another device too.
    @State private var warned = ""

    init(books: BooksModel, editing: String?, done: @escaping (String) -> Void) {
        self.books = books
        self.editing = editing
        self.done = done
        let view = editing.flatMap { books.view($0) }
        let root = BookQuery(text: view?.queryJson) ?? .group()
        _root = State(initialValue: root)
        _name = State(initialValue: view?.name ?? "")
        _order = State(initialValue: view.map { BookOrder(sort: $0.sort, descending: $0.descending) } ?? BookOrder.remembered(for: "search"))
        _opened = State(initialValue: view)
        _openedQuery = State(initialValue: root.json)
    }

    private var info: QueryInfo? { try? describeBookQuery(queryJson: root.json) }

    var body: some View {
        let info = info
        let blank = info?.blank ?? true
        let found = blank ? [] : books.list(BookListing(
            shelf: nil, tag: "", genre: "", text: "", queryJson: root.json, sort: order.sort, descending: order.descending
        ))
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                BookQueryGroup(
                    node: root, parent: nil, depth: 0,
                    genres: books.genres.map(\.genre), tags: books.tags.map(\.tag),
                    revision: revision
                ) { revision += 1 }

                keeping(blank: blank)

                if blank {
                    Text("Say what to look for, and the books that fit show here.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(info?.description ?? "").font(.subheadline)
                        Text(found.isEmpty ? "No book matches." : howManyBooks(found.count))
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    if !found.isEmpty { results(found) }
                }
            }
            .padding(16)
        }
        .background(Color(.systemGroupedBackground))
        .scrollDismissesKeyboard(.interactively)
        .navigationTitle(editing == nil ? "Search" : "Edit view")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                BookSortMenu(order: $order)
            }
        }
        .onChange(of: order) { order in
            // A search that is no view yet is ordered as this device last ordered one.
            if editing == nil { order.remember(for: "search") }
        }
        .safeAreaInset(edge: .bottom) { BooksStatus(books: books) }
        .animation(.default, value: books.said ?? books.status)
        .confirmationDialog("Delete the view “\(name)”?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete view", role: .destructive) {
                // The view gone, this form and the view's list leave the screen (BookHomeView).
                if let editing { books.deleteView(editing) }
            }
        } message: {
            Text("The books it shows are not touched.")
        }
    }

    /// Where the search gets its name and is kept as a view, or the view is deleted.
    private func keeping(blank: Bool) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(editing == nil ? "Keep this search" : "View").font(.headline)
            TextField("Name of the view", text: $name)
                .textFieldStyle(.roundedBorder)
                .textInputAutocapitalization(.sentences)
            if !problem.isEmpty {
                Text(problem).font(.footnote).foregroundStyle(.red)
            }
            HStack {
                Button(editing == nil ? "Save as view" : "Save view", action: save)
                    .buttonStyle(.borderedProminent)
                    .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty || blank)
                if editing != nil {
                    Spacer()
                    Button("Delete view", role: .destructive) { confirmingDelete = true }
                }
            }
            Text("A view is kept with the order its books are shown in.")
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
        .padding(16)
        .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    /// The books the search finds, each the way to its own screen.
    private func results(_ found: [Book]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(found.enumerated()), id: \.element.id) { at, book in
                if at > 0 { Divider() }
                NavigationLink(value: Place.book(book.id)) {
                    BookRow(book: book, cover: books.cover(of: book), showsShelf: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 4)
        .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func save() {
        let name = name.trimmingCharacters(in: .whitespaces)
        var said: (name: String?, query: String?, order: BookOrder?) = (name, root.json, order)
        if let editing, let opened {
            // Of a view that is there, only what was changed here is written:
            // what another device made of the rest while the form was open stays.
            let was = BookOrder(sort: opened.sort, descending: opened.descending)
            said = (name == opened.name ? nil : name, root.json == openedQuery ? nil : root.json, order == was ? nil : order)
            // What was changed here and there is said once before it is written over.
            let now = books.view(editing)
            let both = [
                said.name != nil && now?.name != opened.name ? "the name" : nil,
                said.query != nil && now?.queryJson != opened.queryJson ? "the search" : nil,
                said.order != nil && now.map({ BookOrder(sort: $0.sort, descending: $0.descending) }) != was ? "the order" : nil,
            ].compactMap { $0 }.joined(separator: ", ")
            if !both.isEmpty && both != warned {
                warned = both
                problem = "Changed on another device while this form was open: \(both). Save again to keep what is here, or go back to keep what is there."
                return
            }
        }
        do {
            let saved = try books.saveView(editing, name: said.name, queryJson: said.query, order: said.order)
            problem = ""
            books.say("View saved.")
            done(saved)
        } catch {
            // What the core will not keep, such as a view with no name.
            problem = sentence(error)
        }
    }
}

/// Where a line looks, as the core calls each place and as the form does.
private let fieldNames = [
    ("any", "Anywhere"), ("title", "Title"), ("author", "Author"), ("publisher", "Publisher"),
    ("language", "Language"), ("genre", "Genre"), ("tag", "Tag"), ("notes", "Notes"), ("shelf", "Shelf"),
    ("year", "Year"), ("pages", "Pages"), ("rating", "Stars"), ("timesread", "Times read"),
]
/// The fields that compare a number, each with what the number is.
private let countNames = [
    "year": "Year", "pages": "Number of pages", "rating": "Number of stars", "timesread": "Number of times read",
]
private let comparisons = [
    ("eq", "=", "Exactly"), ("lt", "<", "Less than"), ("gt", ">", "More than"), ("le", "≤", "At most"), ("ge", "≥", "At least"),
]
/// The shelves, as the core calls each in a search.
private let shelves = [("want", BookStatus.want), ("reading", BookStatus.reading), ("read", BookStatus.read)]

private struct BookQueryGroup: View {
    let node: BookQuery
    let parent: BookQuery?
    /// How many groups down this one is; the outermost is at 0.
    let depth: Int
    let genres: [String]
    let tags: [String]
    /// Only so that the form is drawn again after a change.
    let revision: Int
    let changed: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                if parent != nil { NotButton(node: node, changed: changed) }
                Picker("How the lines combine", selection: Binding(get: { node.op }, set: { node.op = $0; changed() })) {
                    Text("All of these").tag("and")
                    Text("Any of these").tag("or")
                }
                .pickerStyle(.segmented)
                if let parent { RemoveButton(node: node, parent: parent, changed: changed) }
            }
            ForEach(node.items) { item in
                if item.isGroup {
                    BookQueryGroup(
                        node: item, parent: node, depth: depth + 1,
                        genres: genres, tags: tags, revision: revision, changed: changed
                    )
                } else {
                    BookQueryLine(node: item, parent: node, genres: genres, tags: tags, revision: revision, changed: changed)
                }
            }
            HStack(spacing: 16) {
                Button { node.items.append(.condition()); changed() } label: { Label("Condition", systemImage: "plus") }
                // No deeper than a line in the new group would still be read.
                if depth + 2 <= Int(bookQueryDepth()) {
                    Button { node.items.append(.group()); changed() } label: { Label("Group", systemImage: "plus.rectangle.on.rectangle") }
                }
            }
            .font(.subheadline.weight(.medium))
        }
        .padding(parent == nil ? 16 : 12)
        .background(
            parent == nil ? Color(.secondarySystemGroupedBackground) : Color.mysync.opacity(0.08),
            in: RoundedRectangle(cornerRadius: 16, style: .continuous)
        )
    }
}

private struct BookQueryLine: View {
    let node: BookQuery
    let parent: BookQuery
    let genres: [String]
    let tags: [String]
    let revision: Int
    let changed: () -> Void

    /// What the line looks for, as it is typed or chosen.
    private var value: Binding<String> {
        Binding(get: { node.value }, set: { node.value = $0; changed() })
    }

    var body: some View {
        HStack(spacing: 8) {
            NotButton(node: node, changed: changed)
            Picker("Where to look", selection: Binding(get: { node.field }, set: { node.field = $0; node.value = ""; node.cmp = "eq"; changed() })) {
                ForEach(fieldNames, id: \.0) { Text($0.1).tag($0.0) }
            }
            .labelsHidden()
            .fixedSize()
            if node.counts {
                Picker("How to compare", selection: Binding(get: { node.cmp }, set: { node.cmp = $0; changed() })) {
                    ForEach(comparisons, id: \.0) { Text($0.1).accessibilityLabel($0.2).tag($0.0) }
                }
                .labelsHidden()
                .fixedSize()
                // Only digits, and for stars a point, where a half can be written:
                // anything else would make the line say nothing.
                TextField("Number", text: Binding(get: { node.value }, set: { node.value = number($0, halves: node.field == "rating"); changed() }))
                    .keyboardType(node.field == "rating" ? .decimalPad : .numberPad)
                    .textFieldStyle(.roundedBorder)
                    .frame(minWidth: 44)
                    .accessibilityLabel(countNames[node.field] ?? "Number")
            } else if node.field == "shelf" {
                Picker("Shelf", selection: value) {
                    Text("Choose a shelf…").tag("")
                    ForEach(shelves, id: \.0) { Text(shelfName($0.1)).tag($0.0) }
                }
                .labelsHidden()
                .fixedSize()
                .frame(maxWidth: .infinity, alignment: .leading)
            } else if node.field == "genre" {
                chooser("Genre", among: genres, none: "No genres yet", choose: "Choose a genre…") { $0 }
            } else if node.field == "tag" {
                chooser("Tag", among: tags, none: "No tags yet", choose: "Choose a tag…") { "#\($0)" }
            } else {
                TextField("Text", text: value)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .textFieldStyle(.roundedBorder)
            }
            RemoveButton(node: node, parent: parent, changed: changed)
        }
    }

    /// One of the genres or the tags the books have, to choose. The one the
    /// search names stays offered when no book has it any more.
    private func chooser(_ what: String, among all: [String], none: String, choose: String, shown: @escaping (String) -> String) -> some View {
        let known = (node.value.isEmpty || all.contains(node.value) ? [] : [node.value]) + all
        return Picker(what, selection: value) {
            Text(known.isEmpty ? none : choose).tag("")
            ForEach(known, id: \.self) { Text(shown($0)).tag($0) }
        }
        .labelsHidden()
        .fixedSize()
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Matches the books the line or group does not match.
private struct NotButton: View {
    let node: BookQuery
    let changed: () -> Void

    var body: some View {
        Button { node.not.toggle(); changed() } label: {
            Text("NOT")
                .font(.caption2.weight(.bold))
                .padding(.horizontal, 7)
                .padding(.vertical, 5)
                .foregroundStyle(node.not ? Color(.systemBackground) : .secondary)
                .background(node.not ? Color.orange : Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(node.not ? "Not: on" : "Not: off")
    }
}

private struct RemoveButton: View {
    let node: BookQuery
    let parent: BookQuery
    let changed: () -> Void

    var body: some View {
        Button { parent.items.removeAll { $0 === node }; changed() } label: {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Remove")
    }
}

/// What was typed for a number, with only what a number has: digits, and
/// with `halves` one point, which a comma is taken for.
private func number(_ typed: String, halves: Bool) -> String {
    var pointed = false
    var kept = ""
    for letter in typed {
        if letter.isASCII, letter.isNumber {
            kept.append(letter)
        } else if halves, !pointed, letter == "." || letter == "," {
            kept.append(".")
            pointed = true
        }
    }
    return kept
}
