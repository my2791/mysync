import MysyncCore
import SwiftUI

/// What a screen shows: all the recipes, those that carry a tag, those a
/// saved search finds, the form a search is put together on, the photos,
/// or one recipe.
enum Place: Hashable {
    case all
    case tag(String)
    /// A saved search, by its id.
    case view(String)
    /// The search form: on a new search, or on the view with this id.
    case search(String?)
    /// Every photo of every recipe.
    case photos
    case recipe(String)

    /// What this device remembers the order of this place's recipes under.
    /// One for every tag: what the recipes say stays out of what is kept
    /// unencrypted. A view keeps its own order.
    var orderKey: String? {
        switch self {
        case .all: return "all"
        case .tag: return "tag"
        case .search(nil): return "search"
        default: return nil
        }
    }
}

/// The way in: all the recipes, the photos, the search and the views kept
/// of it, and the tags.
struct RecipeHomeView: View {
    @ObservedObject var recipes: RecipesModel
    let signOut: () -> Void

    /// The app opens on all the recipes. The first is the list, the tag,
    /// the view, the search or the photos; what follows is what was opened
    /// from there.
    @State private var path: [Place] = [.all]
    @State private var adding = false
    @State private var showBin = false
    @State private var showSettings = false
    /// The settings were asked for from the form a recipe is added on: for the API key.
    @State private var settingsNext = false
    @Environment(\.horizontalSizeClass) private var width

    /// On a wide screen the places and the recipes of the open one are side by side.
    private var sideBySide: Bool { width == .regular }

    /// What is open on top of the first place: beside the places, that is
    /// all the right-hand side has to push.
    private var onTop: Binding<[Place]> {
        Binding(get: { Array(path.dropFirst()) }, set: { path = Array(path.prefix(1)) + $0 })
    }

    var body: some View {
        Group {
            if sideBySide {
                NavigationSplitView {
                    places.navigationSplitViewColumnWidth(min: 260, ideal: 320, max: 400)
                } detail: {
                    NavigationStack(path: onTop) {
                        Group {
                            if let place = path.first {
                                screen(place).id(place)
                            } else {
                                EmptyState(systemImage: "fork.knife", title: "Nothing open.", hint: "Choose the recipes, a view, a tag or the photos.")
                            }
                        }
                        .navigationDestination(for: Place.self) { place in screen(place) }
                    }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $path) {
                    places.navigationDestination(for: Place.self) { place in screen(place) }
                }
            }
        }
        .sheet(isPresented: $adding, onDismiss: {
            // One sheet at a time: the settings open once the form is gone.
            if settingsNext {
                settingsNext = false
                showSettings = true
            }
        }) {
            RecipeAddView(recipes: recipes, settings: {
                settingsNext = true
                adding = false
            }) { id in open(id) }
        }
        .sheet(isPresented: $showBin) { RecipeBinView(recipes: recipes) }
        .sheet(isPresented: $showSettings) { RecipeSettingsView(recipes: recipes, signOut: signOut) }
        .onReceive(recipes.$views) { views in
            // A view deleted, here or on another device, leaves the screen, and its form with it.
            let gone: (Place) -> Bool = { place in
                switch place {
                case let .view(id), let .search(.some(id)): return !views.contains { $0.id == id }
                default: return false
                }
            }
            if path.contains(where: gone) { path.removeAll(where: gone) }
        }
        .alert("Sync", isPresented: Binding(get: { recipes.notice != nil }, set: { if !$0 { recipes.notice = nil } })) {
            Button("OK") {}
        } message: {
            Text(recipes.notice ?? "")
        }
        .alert("That did not work", isPresented: Binding(get: { recipes.problem != nil }, set: { if !$0 { recipes.problem = nil } })) {
            Button("OK") {}
        } message: {
            Text(recipes.problem ?? "")
        }
    }

    /// What one place looks like.
    @ViewBuilder
    private func screen(_ place: Place) -> some View {
        switch place {
        case let .recipe(id):
            RecipeView(recipes: recipes, id: id, show: { path.append($0) }) { close(id) }
        case .photos:
            RecipePhotosView(recipes: recipes) { path.append($0) }
        case let .search(view):
            RecipeSearchView(recipes: recipes, editing: view) { saved in leaveSearch(place, for: saved) }
        default:
            RecipeListView(recipes: recipes, place: place, show: { path.append($0) }) { adding = true }
        }
    }

    /// Shows a recipe on top of the place that is open: the one just added.
    private func open(_ id: String) {
        path = Array(path.prefix(1)) + [.recipe(id)]
    }

    /// Takes a recipe off the screen: it was deleted, here or elsewhere.
    private func close(_ id: String) {
        path.removeAll { $0 == .recipe(id) }
    }

    /// Leaves the search form once its search is kept as a view: a new view
    /// takes the form's place, a changed one is under the form already.
    private func leaveSearch(_ form: Place, for view: String) {
        if form == .search(nil) {
            path = path.map { $0 == form ? .view(view) : $0 }
        } else {
            path.removeAll { $0 == form }
        }
    }

    /// The way to one place: a link that pushes it, or beside its recipes a row that shows it is the open one.
    @ViewBuilder
    private func way(to place: Place, systemImage: String, name: String, count: UInt32) -> some View {
        if sideBySide {
            Button { path = [place] } label: {
                PlaceRow(systemImage: systemImage, name: name, count: count).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .listRowBackground(path.first == place ? Color.mysync.opacity(0.14) : nil)
        } else {
            NavigationLink(value: place) { PlaceRow(systemImage: systemImage, name: name, count: count) }
        }
    }

    /// The recipes, the photos, the search and its views, and the tags.
    private var places: some View {
        List {
            Section {
                way(to: .all, systemImage: "fork.knife", name: "All recipes", count: recipes.counts.recipes)
                way(to: .photos, systemImage: "photo.on.rectangle", name: "Photos", count: recipes.counts.photos)
                way(to: .search(nil), systemImage: "magnifyingglass", name: "Search", count: 0)
            }
            if !recipes.views.isEmpty {
                Section("Views") {
                    ForEach(recipes.views, id: \.id) { view in
                        way(to: .view(view.id), systemImage: "line.3.horizontal.decrease.circle", name: view.name, count: view.count)
                    }
                }
            }
            if !recipes.tags.isEmpty {
                Section("Tags") {
                    ForEach(recipes.tags, id: \.tag) { tag in
                        way(to: .tag(tag.tag), systemImage: "tag", name: tag.tag, count: tag.count)
                    }
                }
            }
            // As on the web: the bin shows when something is in it.
            if recipes.counts.binned > 0 {
                Section {
                    Button { showBin = true } label: {
                        PlaceRow(systemImage: "trash", name: "Bin", count: recipes.counts.binned).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .navigationTitle("Recipes")
        .toolbar {
            ToolbarItem(placement: .navigationBarLeading) {
                Menu {
                    Button { showSettings = true } label: { Label("Settings", systemImage: "gearshape") }
                    Button { showBin = true } label: { Label("Bin", systemImage: "trash") }
                } label: {
                    Label("More", systemImage: "ellipsis.circle")
                }
            }
            ToolbarItem(placement: .primaryAction) {
                Button { adding = true } label: { Label("Add a recipe", systemImage: "plus") }
            }
        }
        .safeAreaInset(edge: .bottom) {
            // Beside an open place, that place's screen already says how the sync stands.
            if !sideBySide || path.isEmpty { RecipesStatus(recipes: recipes) }
        }
        .animation(.default, value: recipes.said ?? recipes.status)
    }
}

/// A way in, and how many recipes or photos are behind it.
struct PlaceRow: View {
    let systemImage: String
    let name: String
    let count: UInt32

    var body: some View {
        HStack {
            Label(name, systemImage: systemImage)
            Spacer()
            if count > 0 {
                Text("\(count)").foregroundStyle(.secondary).monospacedDigit()
            }
        }
    }
}

/// The sync in a few words, what was just done, or what was done to a
/// recipe and can still be taken back.
struct RecipesStatus: View {
    @ObservedObject var recipes: RecipesModel

    var body: some View {
        Group {
            if let done = recipes.undoable {
                HStack(spacing: 14) {
                    Label(done.text, systemImage: "checkmark.circle")
                    Button("Undo") { recipes.undo() }.fontWeight(.semibold)
                }
                .modifier(Capsuled())
            } else if let status = recipes.said ?? recipes.status {
                Label(status, systemImage: recipes.said == nil ? icon : "checkmark.circle")
                    .foregroundStyle(.secondary)
                    .modifier(Capsuled())
            }
        }
        .animation(.default, value: recipes.undoable)
    }

    private var icon: String {
        switch recipes.connection {
        case .ok: return "arrow.triangle.2.circlepath"
        case .offline: return "wifi.slash"
        case .problem: return "exclamationmark.triangle"
        }
    }
}

private struct Capsuled: ViewModifier {
    func body(content: Content) -> some View {
        content
            .font(.footnote.weight(.medium))
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(.regularMaterial, in: Capsule())
            .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
            .padding(.bottom, 8)
            .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}
