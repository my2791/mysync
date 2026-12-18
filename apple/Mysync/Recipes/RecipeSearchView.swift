import MysyncCore
import SwiftUI

/// One line or one group of a search of the recipes. This is only the form,
/// in the shape the core reads (the web app's is app-web/src/recipes); what
/// a search finds is the core's to say.
final class RecipeQuery: Identifiable {
    let isGroup: Bool
    var op = "and"
    var not = false
    var field = "any"
    /// How a line that compares a number does it: eq, lt, gt, le or ge.
    var cmp = "eq"
    var value = ""
    var items: [RecipeQuery] = []

    private init(isGroup: Bool) {
        self.isGroup = isGroup
    }

    static func condition() -> RecipeQuery {
        RecipeQuery(isGroup: false)
    }

    static func group() -> RecipeQuery {
        let node = RecipeQuery(isGroup: true)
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
        items = (fields["items"] as? [Any] ?? []).compactMap { RecipeQuery(json: $0) }
    }

    /// A search as it is stored. Nil for what is none: a search is a group.
    convenience init?(text: String?) {
        guard let data = text?.data(using: .utf8) else { return nil }
        self.init(json: try? JSONSerialization.jsonObject(with: data))
        if !isGroup { return nil }
    }

    /// Whether the line compares a number: minutes, servings, calories, photos.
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

/// The form a search of the recipes is put together on, with the recipes it
/// finds under it, and where it is kept under a name as a view.
struct RecipeSearchView: View {
    @ObservedObject var recipes: RecipesModel
    /// The id of the view being changed; nil for a new search.
    let editing: String?
    /// Called with the id of the view the search was just kept as.
    let done: (String) -> Void

    @State private var root: RecipeQuery
    /// Only so that the form is drawn again after a change.
    @State private var revision = 0
    @State private var name: String
    /// The order the recipes found are shown in, and the view is kept with.
    @State private var order: RecipeOrder
    @State private var problem = ""
    @State private var confirmingDelete = false
    /// The view as the form found it, to tell what was changed here and
    /// what another device changed since; and its search as the form
    /// writes it.
    @State private var opened: SavedRecipeView?
    @State private var openedQuery: String
    /// What was last said to have been changed on another device too.
    @State private var warned = ""

    init(recipes: RecipesModel, editing: String?, done: @escaping (String) -> Void) {
        self.recipes = recipes
        self.editing = editing
        self.done = done
        let view = editing.flatMap { recipes.view($0) }
        let root = RecipeQuery(text: view?.queryJson) ?? .group()
        _root = State(initialValue: root)
        _name = State(initialValue: view?.name ?? "")
        _order = State(initialValue: view.map { RecipeOrder(sort: $0.sort, descending: $0.descending) } ?? RecipeOrder.remembered(for: "search"))
        _opened = State(initialValue: view)
        _openedQuery = State(initialValue: root.json)
    }

    private var info: QueryInfo? { try? describeRecipeQuery(queryJson: root.json) }

    var body: some View {
        let info = info
        let blank = info?.blank ?? true
        let found = blank ? [] : recipes.list(RecipeListing(
            tag: "", text: "", queryJson: root.json, sort: order.sort, descending: order.descending
        ))
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                RecipeQueryGroup(
                    node: root, parent: nil, depth: 0,
                    tags: recipes.tags.map(\.tag),
                    revision: revision
                ) { revision += 1 }

                keeping(blank: blank)

                if blank {
                    Text("Say what to look for, and the recipes that fit show here.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(info?.description ?? "").font(.subheadline)
                        Text(found.isEmpty ? "No recipe fits this search." : howManyRecipes(found.count))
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
                RecipeSortMenu(order: $order)
            }
        }
        .onChange(of: order) { order in
            // A search that is no view yet is ordered as this device last ordered one.
            if editing == nil { order.remember(for: "search") }
        }
        .safeAreaInset(edge: .bottom) { RecipesStatus(recipes: recipes) }
        .animation(.default, value: recipes.said ?? recipes.status)
        .confirmationDialog("Delete the view “\(name)”?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete view", role: .destructive) {
                // The view gone, this form and the view's list leave the screen (RecipeHomeView).
                if let editing { recipes.deleteView(editing) }
            }
        } message: {
            Text("The recipes it shows are not touched.")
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
            Text("A view is kept with the order its recipes are shown in.")
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
        .padding(16)
        .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    /// The recipes the search finds, each the way to its own screen.
    private func results(_ found: [Recipe]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(found.enumerated()), id: \.element.id) { at, recipe in
                if at > 0 { Divider() }
                NavigationLink(value: Place.recipe(recipe.id)) {
                    RecipeRow(recipe: recipe, picture: recipes.picture(of: recipe))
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
        var said: (name: String?, query: String?, order: RecipeOrder?) = (name, root.json, order)
        if let editing, let opened {
            // Of a view that is there, only what was changed here is written:
            // what another device made of the rest while the form was open stays.
            let was = RecipeOrder(sort: opened.sort, descending: opened.descending)
            said = (name == opened.name ? nil : name, root.json == openedQuery ? nil : root.json, order == was ? nil : order)
            // What was changed here and there is said once before it is written over.
            let now = recipes.view(editing)
            let both = [
                said.name != nil && now?.name != opened.name ? "the name" : nil,
                said.query != nil && now?.queryJson != opened.queryJson ? "the search" : nil,
                said.order != nil && now.map({ RecipeOrder(sort: $0.sort, descending: $0.descending) }) != was ? "the order" : nil,
            ].compactMap { $0 }.joined(separator: ", ")
            if !both.isEmpty && both != warned {
                warned = both
                problem = "Changed on another device while this form was open: \(both). Save again to keep what is here, or go back to keep what is there."
                return
            }
        }
        do {
            let saved = try recipes.saveView(editing, name: said.name, queryJson: said.query, order: said.order)
            problem = ""
            recipes.say("View saved.")
            done(saved)
        } catch {
            // What the core will not keep, such as a view with no name.
            problem = sentence(error)
        }
    }
}

/// Where a line looks, as the core calls each place and as the form does.
private let fieldNames = [
    ("any", "Anywhere"), ("title", "Title"), ("ingredient", "Ingredient"), ("steps", "Steps"),
    ("tag", "Tag"), ("source", "Source"), ("notes", "Notes"), ("origin", "Came from"),
    ("time", "Minutes"), ("servings", "Servings"), ("calories", "Calories"), ("photos", "Photos"),
]
/// The fields that compare a number, each with what the number is.
private let countNames = [
    "time": "Minutes it takes", "servings": "Number of servings", "calories": "kcal a serving", "photos": "Number of photos",
]
private let comparisons = [
    ("eq", "=", "Exactly"), ("lt", "<", "Less than"), ("gt", ">", "More than"), ("le", "≤", "At most"), ("ge", "≥", "At least"),
]
/// Where a recipe can have come from, as the core calls each in a search.
private let cameFrom = [
    ("paper", "A photo of the recipe"), ("dish", "A photo of the dish"), ("text", "Text"), ("link", "A web page"), ("typed", "Typed in"),
]

private struct RecipeQueryGroup: View {
    let node: RecipeQuery
    let parent: RecipeQuery?
    /// How many groups down this one is; the outermost is at 0.
    let depth: Int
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
                    RecipeQueryGroup(
                        node: item, parent: node, depth: depth + 1,
                        tags: tags, revision: revision, changed: changed
                    )
                } else {
                    RecipeQueryLine(node: item, parent: node, tags: tags, revision: revision, changed: changed)
                }
            }
            HStack(spacing: 16) {
                Button { node.items.append(.condition()); changed() } label: { Label("Condition", systemImage: "plus") }
                // No deeper than a line in the new group would still be read:
                // a search of the recipes goes as deep as one of the books.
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

private struct RecipeQueryLine: View {
    let node: RecipeQuery
    let parent: RecipeQuery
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
                // Only digits: anything else would make the line say nothing.
                TextField("Number", text: Binding(get: { node.value }, set: { node.value = $0.filter { $0.isASCII && $0.isNumber }; changed() }))
                    .keyboardType(.numberPad)
                    .textFieldStyle(.roundedBorder)
                    .frame(minWidth: 44)
                    .accessibilityLabel(countNames[node.field] ?? "Number")
            } else if node.field == "origin" {
                Picker("Came from", selection: value) {
                    Text("Choose where from…").tag("")
                    ForEach(cameFrom, id: \.0) { Text($0.1).tag($0.0) }
                }
                .labelsHidden()
                .fixedSize()
                .frame(maxWidth: .infinity, alignment: .leading)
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

    /// One of the tags the recipes carry, to choose. The one the search
    /// names stays offered when no recipe carries it any more.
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

/// Matches the recipes the line or group does not match.
private struct NotButton: View {
    let node: RecipeQuery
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
    let node: RecipeQuery
    let parent: RecipeQuery
    let changed: () -> Void

    var body: some View {
        Button { parent.items.removeAll { $0 === node }; changed() } label: {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Remove")
    }
}
