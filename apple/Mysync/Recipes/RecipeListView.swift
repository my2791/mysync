import MysyncCore
import SwiftUI
import UIKit

/// The recipes of one place: all of them, those of a tag or those a saved
/// search finds, in the order chosen for it, with a search field on top.
struct RecipeListView: View {
    @ObservedObject var recipes: RecipesModel
    let place: Place
    /// Opens another place on top of this one: the form a view is changed on.
    let show: (Place) -> Void
    /// Opens the sheet a recipe is added on.
    let add: () -> Void

    @State private var typed = ""
    /// The order chosen here for anything but a view: this device remembers
    /// it for each kind of list.
    @State private var chosen: RecipeOrder

    init(recipes: RecipesModel, place: Place, show: @escaping (Place) -> Void, add: @escaping () -> Void) {
        self.recipes = recipes
        self.place = place
        self.show = show
        self.add = add
        _chosen = State(initialValue: place.orderKey.map { RecipeOrder.remembered(for: $0) } ?? RecipeOrder())
    }

    /// The saved search this shows, when it shows one that is still there.
    private var view: SavedRecipeView? {
        if case let .view(id) = place { return recipes.view(id) }
        return nil
    }

    private var title: String {
        switch place {
        case let .tag(tag): return "#\(tag)"
        case .view: return view?.name ?? "View"
        default: return "All recipes"
        }
    }

    private var tag: String {
        if case let .tag(tag) = place { return tag }
        return ""
    }

    /// The order the recipes are shown in. A view's is its own, kept with
    /// it on every device; any other list's is this device's to remember.
    private var order: Binding<RecipeOrder> {
        Binding(
            get: { view.map { RecipeOrder(sort: $0.sort, descending: $0.descending) } ?? chosen },
            set: { order in
                if let view {
                    recipes.reorder(view, order)
                } else {
                    chosen = order
                    if let key = place.orderKey { order.remember(for: key) }
                }
            }
        )
    }

    /// What to say when there is nothing here, and what to do about it.
    private var nothing: (title: String, hint: String) {
        switch place {
        case .tag: return ("No recipe carries this tag.", "")
        case .view: return view == nil ? ("This view was deleted.", "") : ("No recipe fits this view.", "Edit changes what it looks for.")
        default: return ("No recipes yet.", "Add the first one with +: from a photo, a text, a link, or typed in.")
        }
    }

    /// The recipes to show. A view that is gone shows none.
    private func shown(_ sought: String) -> [Recipe] {
        if case .view = place, view == nil { return [] }
        let order = order.wrappedValue
        return recipes.list(RecipeListing(
            tag: tag, text: sought, queryJson: view?.queryJson, sort: order.sort, descending: order.descending
        ))
    }

    var body: some View {
        let sought = typed.trimmingCharacters(in: .whitespaces)
        let shown = shown(sought)
        List {
            if let view, !view.description.isEmpty {
                // What the view looks for, in words.
                Text(view.description)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .listRowSeparator(.hidden)
            }
            ForEach(shown, id: \.id) { recipe in
                NavigationLink(value: Place.recipe(recipe.id)) {
                    RecipeRow(recipe: recipe, picture: recipes.picture(of: recipe))
                }
                .swipeActions {
                    Button(role: .destructive) {
                        recipes.trash(recipe.id)
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                }
            }
        }
        .listStyle(.plain)
        .overlay {
            if !shown.isEmpty {
                EmptyView()
            } else if !sought.isEmpty {
                EmptyState(systemImage: "magnifyingglass", title: "No recipe with that in it here.")
            } else if recipes.fetching {
                // Not "no recipes" while they are still on their way here.
                ProgressView("Fetching your recipes…")
            } else {
                EmptyState(systemImage: "fork.knife", title: nothing.title, hint: nothing.hint)
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $typed, prompt: "Title, ingredients, steps, tags, notes")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                if let view {
                    // The form the view's search is changed on, on top of its recipes.
                    Button("Edit") { show(.search(view.id)) }
                }
                RecipeSortMenu(order: order)
                Button(action: add) { Label("Add a recipe", systemImage: "plus") }
            }
        }
        .safeAreaInset(edge: .bottom) { RecipesStatus(recipes: recipes) }
        .animation(.default, value: recipes.said ?? recipes.status)
    }
}

/// A recipe in a list: its picture, what it is called, how long it takes,
/// for how many it is and what a serving holds.
struct RecipeRow: View {
    let recipe: Recipe
    let picture: UIImage?

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            DishView(image: picture, side: 52)
            VStack(alignment: .leading, spacing: 3) {
                Text(recipe.title).font(.headline).lineLimit(2)
                if !under.isEmpty {
                    Text(under).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                }
                if !recipe.tags.isEmpty {
                    Text(recipe.tags.map { "#\($0)" }.joined(separator: " "))
                        .font(.footnote)
                        .foregroundStyle(Color.mysync)
                        .lineLimit(1)
                }
                if recipe.origin == .dish || recipe.photos > 0 {
                    HStack(spacing: 10) {
                        if recipe.origin == .dish {
                            // A guess from a photo of the dish, not a recipe somebody wrote down.
                            Label("Suggested", systemImage: "sparkles")
                        }
                        if recipe.photos > 0 {
                            Label("\(recipe.photos)", systemImage: "photo").accessibilityLabel(howManyPhotos(recipe.photos))
                        }
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                if recipe.conflictOf != nil {
                    Label("Conflict copy", systemImage: "arrow.triangle.branch")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.orange)
                }
            }
        }
        .padding(.vertical, 2)
    }

    /// How long it takes, for how many, and the calories of a serving, in one line.
    private var under: String {
        var parts: [String] = []
        if let minutes = recipe.totalMinutes, minutes > 0 { parts.append(minutesText(minutes)) }
        if let servings = recipe.servings, servings > 0 { parts.append("\(servings) serving\(servings == 1 ? "" : "s")") }
        if let kcal = recipe.nutrition?.kcal, kcal > 0 { parts.append("\(kcal) kcal") }
        return parts.joined(separator: " · ")
    }
}

/// The picture a recipe shows, square, or a plain mark where it has none.
struct DishView: View {
    let image: UIImage?
    let side: CGFloat

    var body: some View {
        ZStack {
            Color.mysync.opacity(0.12)
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .frame(width: side, height: side)
            } else {
                Image(systemName: "fork.knife")
                    .font(.system(size: side * 0.38))
                    .foregroundStyle(Color.mysync.opacity(0.7))
            }
        }
        .frame(width: side, height: side)
        .clipShape(RoundedRectangle(cornerRadius: max(4, side / 9)))
        .accessibilityHidden(true)
    }
}

/// The deleted recipes. They stay until the bin is emptied, which is the
/// only thing in the app that deletes a recipe for good.
struct RecipeBinView: View {
    @ObservedObject var recipes: RecipesModel
    @State private var confirming = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                ForEach(recipes.bin, id: \.id) { recipe in
                    HStack {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(recipe.title)
                            if recipe.photos > 0 {
                                Text("With \(howManyPhotos(recipe.photos))").font(.footnote).foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        Button("Restore") { recipes.restore(recipe.id) }
                            .buttonStyle(.bordered)
                    }
                }
                Section {
                } footer: {
                    Text(recipes.bin.isEmpty ? "The bin is empty." : "Recipes stay here until you empty the bin. A recipe comes back with its photos.")
                }
            }
            .navigationTitle("Bin")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .destructiveAction) {
                    Button("Empty bin", role: .destructive) { confirming = true }
                        .disabled(recipes.bin.isEmpty)
                }
            }
            .confirmationDialog("Delete \(howManyRecipes(recipes.bin.count)) for good?", isPresented: $confirming, titleVisibility: .visible) {
                Button("Empty bin", role: .destructive) {
                    recipes.emptyBin()
                    dismiss()
                }
            } message: {
                Text("A recipe goes with its photos. This cannot be undone.")
            }
        }
    }
}
