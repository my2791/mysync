import MysyncCore
import PhotosUI
import SwiftUI

/// One recipe: what it is called and where it is from, what goes into it,
/// for as many as are at the table, how it is made, what a serving holds,
/// the notes on it and the photos kept with it.
struct RecipeView: View {
    @ObservedObject var recipes: RecipesModel
    let id: String
    /// Opens another place on top of this recipe: the list of one of its tags.
    let show: (Place) -> Void
    /// Takes this recipe off the screen: it was deleted, here or elsewhere.
    let close: () -> Void

    @State private var editing = false
    /// How many the ingredients are shown for, when that is not as written.
    @State private var scaledTo: UInt32?
    @State private var problem: String?
    /// The pictures chosen from the library, until they are taken in.
    @State private var picked: [PhotosPickerItem] = []
    /// How many of the pictures that were chosen are still to be read.
    @State private var waiting = 0
    /// The camera is open.
    @State private var shooting = false
    /// The photos that are looked at, large.
    @State private var viewing: PhotoViewing?

    var body: some View {
        // Read at every change, so that a sync shows at once. One in the bin is not shown.
        let recipe = recipes.recipe(id).flatMap { $0.trashedAt == nil ? $0 : nil }
        List {
            if let recipe {
                if recipe.conflictOf != nil {
                    Section {
                        Label {
                            Text("**Conflict copy.** This recipe was changed on two devices at once. This is the version from this device; the other recipe has the other one. Keep the right one and delete the other.")
                                .font(.footnote)
                        } icon: {
                            Image(systemName: "arrow.triangle.branch")
                        }
                        .foregroundStyle(.orange)
                        .listRowBackground(Color.orange.opacity(0.12))
                    }
                }
                head(recipe)
                ingredients(of: recipe)
                steps(of: recipe)
                rest(of: recipe)
                photos(of: recipe)
                Section {
                } footer: {
                    Text("Added \(stamp(recipe.createdAt)). Changed \(stamp(recipe.updatedAt)).")
                }
            }
        }
        .navigationTitle(recipe?.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) { RecipesStatus(recipes: recipes) }
        .animation(.default, value: recipes.said ?? recipes.status)
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button("Edit") { editing = true }
                Menu {
                    Button(role: .destructive) {
                        recipes.trash(id)
                        close()
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                } label: {
                    Label("More", systemImage: "ellipsis.circle")
                }
            }
        }
        .sheet(isPresented: $editing) {
            RecipeEditView(recipes: recipes, id: id)
        }
        .sheet(item: $viewing) { viewing in
            PhotoViewer(recipes: recipes, ids: viewing.photos, start: viewing.at)
        }
        .fullScreenCover(isPresented: $shooting) {
            CameraView { image in
                shooting = false
                // As the camera took it, at the weight of a photo.
                guard let picture = image?.jpegData(compressionQuality: 0.92) else { return }
                Task { await add(picture) }
            }
            .ignoresSafeArea()
        }
        .onChange(of: picked) { items in
            guard !items.isEmpty else { return }
            picked = []
            Task { await take(items) }
        }
        .alert("That did not work", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
            Button("OK") {}
        } message: {
            Text(problem ?? "")
        }
        .onChange(of: recipe == nil) { gone in
            // Deleted, here or on another device.
            if gone { close() }
        }
    }

    /// What the recipe is: its picture, what it is called, where it is
    /// from, how long it takes, its tags, each the way to the other recipes
    /// that carry it, and how it came here.
    private func head(_ recipe: Recipe) -> some View {
        Section {
            HStack(alignment: .top, spacing: 16) {
                picture(of: recipe)
                VStack(alignment: .leading, spacing: 6) {
                    Text(recipe.title).font(.title3.weight(.semibold))
                    if !recipe.source.isEmpty {
                        if let link = linkOf(recipe.source) {
                            // The address of a page: followed in the browser, which is told nothing of where from.
                            Link(destination: link) {
                                Text("From \(hostName(of: link))")
                            }
                            .font(.subheadline)
                        } else {
                            Text("From \(recipe.source)").font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                    if !facts(recipe).isEmpty {
                        Text(facts(recipe)).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            .padding(.vertical, 4)
            if !recipe.tags.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(recipe.tags, id: \.self) { tag in
                            Button {
                                show(.tag(tag))
                            } label: {
                                TagChip(text: tag, systemImage: "tag")
                            }
                            .buttonStyle(.borderless)
                            .accessibilityHint("Shows the recipes with this tag")
                        }
                    }
                }
            }
            if let origin = originText(recipe.origin) {
                Label("\(origin).", systemImage: recipe.origin == .dish ? "sparkles" : "text.viewfinder")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// The picture the recipe shows: tapped, it opens large among the recipe's photos.
    @ViewBuilder
    private func picture(of recipe: Recipe) -> some View {
        let kept = recipes.photos(of: recipe.id)
        if let at = kept.firstIndex(where: { $0.id == recipe.picture }) {
            Button {
                viewing = PhotoViewing(photos: kept.map(\.id), at: at)
            } label: {
                DishView(image: recipes.picture(of: recipe), side: 96)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("Open the photo")
        } else {
            DishView(image: nil, side: 96)
        }
    }

    /// What goes into it, for as many as the recipe says or as many as are
    /// at the table: the core works the amounts out.
    @ViewBuilder
    private func ingredients(of recipe: Recipe) -> some View {
        if !recipe.ingredients.isEmpty {
            let written = recipe.servings ?? 1
            let many = scaledTo ?? written
            let lines = many == written ? recipe.ingredients : recipes.ingredients(of: recipe, for: many)
            Section {
                // Only amounts can be worked out for another number at the table.
                if recipe.ingredients.contains(where: { !$0.heading && !$0.amount.isEmpty }) {
                    Stepper(value: Binding(get: { many }, set: { scaledTo = $0 == written ? nil : $0 }), in: 1...999) {
                        Text(recipe.servings == nil ? "× \(many)" : "\(many) serving\(many == 1 ? "" : "s")")
                            .font(.subheadline.weight(.medium))
                    }
                    if many != written {
                        Button(recipe.servings == nil ? "As written" : "As written (\(written))") { scaledTo = nil }
                            .font(.subheadline)
                    }
                }
                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                    IngredientRow(line: line)
                }
            } header: {
                Text("Ingredients")
            }
        }
    }

    /// How it is made, a step after the other.
    @ViewBuilder
    private func steps(of recipe: Recipe) -> some View {
        if !recipe.steps.isEmpty {
            Section("Steps") {
                ForEach(Array(recipe.steps.enumerated()), id: \.offset) { at, step in
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        Text("\(at + 1)")
                            .font(.headline.monospacedDigit())
                            .foregroundStyle(Color.mysync)
                            .frame(minWidth: 22, alignment: .trailing)
                        Text(step).textSelection(.enabled)
                    }
                    .padding(.vertical, 2)
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }

    /// What a serving holds, and the notes on the recipe.
    @ViewBuilder
    private func rest(of recipe: Recipe) -> some View {
        if let nutrition = recipe.nutrition, !holds(nutrition).isEmpty {
            Section {
                Text(holds(nutrition))
            } header: {
                Text("A serving holds")
            } footer: {
                if nutrition.estimated { Text("An estimate from the ingredients, not a measurement.") }
            }
        }
        if !recipe.notes.isEmpty {
            Section("Notes") {
                Text(recipe.notes).textSelection(.enabled)
            }
        }
    }

    /// The photos kept with the recipe, small, each opening the photo
    /// itself; and the ways to add one: from the library, or with the camera.
    @ViewBuilder
    private func photos(of recipe: Recipe) -> some View {
        let kept = recipes.photos(of: recipe.id)
        Section {
            if !kept.isEmpty {
                PhotoGrid(recipes: recipes, photos: kept) { at in
                    viewing = PhotoViewing(photos: kept.map(\.id), at: at)
                }
            }
            PhotosPicker(selection: $picked, maxSelectionCount: 20, matching: .images) {
                Label("Add photos", systemImage: "photo.on.rectangle")
            }
            if CameraView.available {
                Button {
                    shooting = true
                } label: {
                    Label("Take a photo", systemImage: "camera")
                }
            }
            if recipes.sendingPhotos + waiting > 0 {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Sending \(howManyPhotos(recipes.sendingPhotos + waiting))…").foregroundStyle(.secondary)
                }
            }
        } header: {
            Text("Photos")
        } footer: {
            Text("A photo is kept as it was taken, encrypted, on your server. This device fetches it when you open it, and needs the server to add one.")
        }
    }

    /// Takes in the pictures chosen from the library one at a time: each is
    /// read, sent and let go before the next is read, so that twenty of
    /// them weigh no more on the phone than one.
    private func take(_ items: [PhotosPickerItem]) async {
        waiting += items.count
        var (failed, why) = (0, "")
        for item in items {
            let picture = try? await item.loadTransferable(type: Data.self)
            waiting -= 1
            do {
                guard let picture else { throw PhotoProblem(text: "A picture could not be read.") }
                try await recipes.addPhoto(to: id, picture: picture, role: .dish)
            } catch {
                failed += 1
                why = photoProblem(error)
            }
        }
        report(all: items.count, failed: failed, why: why)
    }

    /// Keeps one picture with this recipe: the one the camera took.
    private func add(_ picture: Data) async {
        do {
            try await recipes.addPhoto(to: id, picture: picture, role: .dish)
            report(all: 1, failed: 0, why: "")
        } catch {
            report(all: 1, failed: 1, why: photoProblem(error))
        }
    }

    /// Says how adding photos went.
    private func report(all: Int, failed: Int, why: String) {
        if failed == 0 {
            recipes.say(all == 1 ? "Photo added." : "\(all) photos added.")
        } else {
            problem = all == 1 ? why : "\(failed) of \(all) photos were not added. \(why)"
        }
    }

    /// How long it takes to prepare and to cook, in one line.
    private func facts(_ recipe: Recipe) -> String {
        var parts: [String] = []
        if let prep = recipe.prepMinutes, prep > 0 { parts.append("Prepare \(minutesText(prep))") }
        if let cook = recipe.cookMinutes, cook > 0 { parts.append("Cook \(minutesText(cook))") }
        if parts.count == 2, let total = recipe.totalMinutes { parts.append("\(minutesText(total)) in all") }
        return parts.joined(separator: " · ")
    }

    /// What a serving holds, as far as it is known, in one line.
    private func holds(_ nutrition: RecipeNutrition) -> String {
        var parts: [String] = []
        if nutrition.kcal > 0 { parts.append("\(nutrition.kcal) kcal") }
        if nutrition.protein > 0 { parts.append("\(nutrition.protein) g protein") }
        if nutrition.carbs > 0 { parts.append("\(nutrition.carbs) g carbohydrates") }
        if nutrition.fat > 0 { parts.append("\(nutrition.fat) g fat") }
        return parts.joined(separator: " · ")
    }

    private func stamp(_ milliseconds: Int64) -> String {
        Date(timeIntervalSince1970: Double(milliseconds) / 1000).formatted(date: .abbreviated, time: .omitted)
    }
}

/// One line of the ingredients, as it is read: how much of what, or a
/// heading over the lines that follow.
struct IngredientRow: View {
    let line: RecipeIngredient

    var body: some View {
        if line.heading {
            Text(line.name)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.secondary)
                .padding(.top, 4)
        } else {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(much)
                    .fontWeight(.semibold)
                    .frame(minWidth: 64, alignment: .trailing)
                (Text(line.name) + Text(line.note.isEmpty ? "" : ", \(line.note)").foregroundColor(.secondary))
                    .textSelection(.enabled)
            }
            .accessibilityElement(children: .combine)
        }
    }

    private var much: String {
        [line.amount, line.unit].filter { !$0.isEmpty }.joined(separator: " ")
    }
}
