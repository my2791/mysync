import MysyncCore
import SwiftUI
import UIKit

/// What the model made of what it was given, to be checked before it is
/// saved, and the pictures it read: they are the recipe's once it is.
struct ScanRead {
    let scanned: ScannedRecipe
    let pictures: [Data]
    /// What was read: photos of the recipe, a photo of the dish, a text or a link.
    let kind: RecipeOrigin
}

/// One line of the ingredients in the form: how much of what, or a heading
/// over the lines that follow.
private struct Line: Identifiable, Equatable {
    let id = UUID()
    /// What the core calls it; empty for one added here.
    var name = ""
    var heading = false
    var amount = ""
    var unit = ""
    var what = ""
    var note = ""

    init(heading: Bool) {
        self.heading = heading
    }

    init(_ line: RecipeIngredient) {
        (name, heading, amount, unit, what, note) = (line.id, line.heading, line.amount, line.unit, line.name, line.note)
    }

    /// Whether anything is written on it.
    var said: Bool {
        let parts = heading ? [what] : [amount, unit, what, note]
        return parts.contains { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
    }

    /// As the core takes it. A heading has only its words.
    var ingredient: RecipeIngredient {
        heading
            ? RecipeIngredient(id: name, heading: true, amount: "", unit: "", name: what, note: "")
            : RecipeIngredient(id: name, heading: false, amount: amount, unit: unit, name: what, note: note)
    }

    static func == (a: Line, b: Line) -> Bool { a.ingredient == b.ingredient }
}

/// What is in the form, in a shape the form can hold.
private struct Draft: Equatable {
    var title = ""
    var source = ""
    var servings = ""
    var prep = ""
    var cook = ""
    var lines: [Line] = []
    /// One step a line, with an empty line between them.
    var steps = ""
    /// As typed, with spaces between.
    var tags = ""
    var kcal = ""
    var protein = ""
    var carbs = ""
    var fat = ""
    var notes = ""

    init() {}

    init(
        title: String, source: String, servings: UInt32?, prep: UInt32?, cook: UInt32?,
        ingredients: [RecipeIngredient], steps: [String], notes: String, tags: [String], nutrition: RecipeNutrition?
    ) {
        let count: (UInt32?) -> String = { $0.flatMap { $0 > 0 ? String($0) : nil } ?? "" }
        (self.title, self.source, self.notes) = (title, source, notes)
        (self.servings, self.prep, self.cook) = (count(servings), count(prep), count(cook))
        lines = ingredients.map { Line($0) }
        self.steps = steps.joined(separator: "\n\n")
        self.tags = tags.joined(separator: " ")
        (kcal, protein, carbs, fat) = (count(nutrition?.kcal), count(nutrition?.protein), count(nutrition?.carbs), count(nutrition?.fat))
    }

    init(_ recipe: Recipe) {
        self.init(
            title: recipe.title, source: recipe.source, servings: recipe.servings, prep: recipe.prepMinutes, cook: recipe.cookMinutes,
            ingredients: recipe.ingredients, steps: recipe.steps, notes: recipe.notes, tags: recipe.tags, nutrition: recipe.nutrition
        )
    }

    init(_ typed: TypedRecipe) {
        self.init(
            title: typed.title, source: typed.source, servings: typed.servings, prep: typed.prepMinutes, cook: typed.cookMinutes,
            ingredients: typed.ingredients, steps: typed.steps, notes: typed.notes, tags: typed.tags, nutrition: typed.nutrition
        )
    }

    var tagList: [String] {
        tags.split(whereSeparator: { $0.isWhitespace || $0 == "," }).map(String.init)
    }

    /// The numbers of the form, each with what it counts; nil where one is no number.
    private func counts() -> [UInt32]? {
        var read: [UInt32] = []
        for typed in [servings, prep, cook, kcal, protein, carbs, fat] {
            let digits = typed.trimmingCharacters(in: .whitespaces)
            guard let number = digits.isEmpty ? 0 : UInt32(digits) else { return nil }
            read.append(number)
        }
        return read
    }

    /// As the core takes it; nil when a number of the form is none. What a
    /// serving holds stays marked as worked out (`was` estimated) until
    /// one of its numbers is changed.
    func typed(estimatedAs was: RecipeNutrition?) -> TypedRecipe? {
        guard let counts = counts() else { return nil }
        let some: (UInt32) -> UInt32? = { $0 > 0 ? $0 : nil }
        var nutrition: RecipeNutrition?
        if counts[3...].contains(where: { $0 > 0 }) {
            let same = was.map { [$0.kcal, $0.protein, $0.carbs, $0.fat] == Array(counts[3...]) } ?? false
            nutrition = RecipeNutrition(
                kcal: counts[3], protein: counts[4], carbs: counts[5], fat: counts[6], estimated: same && (was?.estimated ?? false)
            )
        }
        return TypedRecipe(
            title: title,
            source: source,
            servings: some(counts[0]),
            prepMinutes: some(counts[1]),
            cookMinutes: some(counts[2]),
            ingredients: lines.filter(\.said).map(\.ingredient),
            steps: steps.split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty },
            notes: notes,
            tags: tagList,
            nutrition: nutrition,
            origin: nil,
            untouched: []
        )
    }
}

/// What a form of a recipe holds, as the core names each field, as a
/// sentence does, and its value to compare.
private func fields(_ typed: TypedRecipe) -> [(field: String, name: String, value: AnyHashable)] {
    [
        ("title", "the title", AnyHashable(typed.title)),
        ("source", "the source", AnyHashable(typed.source)),
        ("servings", "the servings", AnyHashable(typed.servings)),
        ("prepMinutes", "the time to prepare", AnyHashable(typed.prepMinutes)),
        ("cookMinutes", "the time to cook", AnyHashable(typed.cookMinutes)),
        ("ingredients", "the ingredients", AnyHashable(typed.ingredients)),
        ("steps", "the steps", AnyHashable(typed.steps)),
        ("notes", "the notes", AnyHashable(typed.notes)),
        ("tags", "the tags", AnyHashable(typed.tags)),
        ("nutrition", "the nutrition", AnyHashable(typed.nutrition)),
    ]
}

/// The same of a recipe as it is stored.
private func fields(_ recipe: Recipe) -> [(field: String, name: String, value: AnyHashable)] {
    fields(TypedRecipe(
        title: recipe.title, source: recipe.source, servings: recipe.servings,
        prepMinutes: recipe.prepMinutes, cookMinutes: recipe.cookMinutes,
        ingredients: recipe.ingredients, steps: recipe.steps, notes: recipe.notes, tags: recipe.tags,
        nutrition: recipe.nutrition, origin: nil, untouched: []
    ))
}

/// The form a recipe is changed on, as a sheet of its own.
struct RecipeEditView: View {
    @ObservedObject var recipes: RecipesModel
    let id: String

    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            RecipeForm(recipes: recipes, id: id, read: nil, cancel: "Cancel", leave: { dismiss() }, saved: { _ in dismiss() })
        }
    }
}

/// The form a recipe is written on: a new one, empty or as the model read it,
/// or one being changed. It stands inside a NavigationStack.
struct RecipeForm: View {
    @ObservedObject var recipes: RecipesModel
    /// The recipe being changed; nil for a new one.
    let id: String?
    /// What a new recipe starts from, when it was read.
    let read: ScanRead?
    /// What the way out without saving is called: "Cancel", or "Back".
    let cancel: String
    /// Leaves the form without saving.
    let leave: () -> Void
    /// Called with the recipe's id once it is stored.
    let saved: (String) -> Void

    @State private var draft = Draft()
    /// What the form started with, to tell whether anything was typed.
    @State private var before = Draft()
    /// The recipe as the form found it, to tell what another device changed since.
    @State private var opened: Recipe?
    /// What a serving held when the form opened, and whether that was worked out.
    @State private var nutrition: RecipeNutrition?
    /// What was last said to have been changed on another device too.
    @State private var warned = ""
    @State private var loaded = false
    /// The photos a recipe was read from are its photos, unless that is not wanted.
    @State private var keeping = true
    /// The lines of the ingredients are being moved about.
    @State private var editMode = EditMode.inactive
    @State private var problem = ""
    @State private var confirmingDiscard = false

    /// A recipe that was read is something to lose, typed in or not.
    private var changed: Bool { draft != before || (id == nil && read != nil) }

    /// A new recipe can be saved as soon as it has a title; a recipe being
    /// changed, once something is different.
    private var canSave: Bool {
        id == nil ? !draft.title.trimmingCharacters(in: .whitespaces).isEmpty : changed
    }

    /// The tags other recipes carry that this one does not yet.
    private var offered: [String] {
        let has = draft.tagList.map { $0.lowercased() }
        return recipes.tags.map(\.tag).filter { !has.contains($0.lowercased()) }
    }

    var body: some View {
        Form {
            if let read { readSection(read) }
            Section {
                TextField("Title", text: $draft.title, axis: .vertical)
                    .textInputAutocapitalization(.sentences)
                TextField("From: a book, a person, the address of a page", text: $draft.source, axis: .vertical)
            }
            Section {
                Field(label: "Servings", prompt: "4", text: $draft.servings)
                Field(label: "Prepare (min)", prompt: "15", text: $draft.prep)
                Field(label: "Cook (min)", prompt: "30", text: $draft.cook)
            }
            ingredientsSection
            Section {
                TextField("Steps", text: $draft.steps, axis: .vertical)
                    .lineLimit(6...)
                    .textInputAutocapitalization(.sentences)
                    .autocorrectionDisabled(false)
            } header: {
                Text("Steps")
            } footer: {
                Text("One step a line; an empty line between them reads better.")
            }
            tagsSection
            Section {
                Field(label: "kcal", prompt: "", text: $draft.kcal)
                Field(label: "Protein (g)", prompt: "", text: $draft.protein)
                Field(label: "Carbohydrates (g)", prompt: "", text: $draft.carbs)
                Field(label: "Fat (g)", prompt: "", text: $draft.fat)
            } header: {
                Text("A serving holds")
            } footer: {
                if nutrition?.estimated == true {
                    Text("Worked out from the ingredients: an estimate, until you change a number.")
                }
            }
            Section("Notes") {
                TextField("Notes", text: $draft.notes, axis: .vertical)
                    .lineLimit(3...)
                    .textInputAutocapitalization(.sentences)
                    .autocorrectionDisabled(false)
            }
            if let read, !read.pictures.isEmpty {
                Section {
                    Toggle(
                        read.pictures.count == 1 ? "Keep the photo with the recipe" : "Keep the \(read.pictures.count) photos with the recipe",
                        isOn: $keeping
                    )
                } footer: {
                    Text("Kept as it was taken, encrypted, on your server.")
                }
            }
            if !problem.isEmpty {
                Section { Text(problem).foregroundStyle(.red) }
            }
            if let id {
                Section {
                    Button("Delete recipe", role: .destructive) {
                        recipes.trash(id)
                        leave()
                    }
                }
            }
        }
        .environment(\.editMode, $editMode)
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .scrollDismissesKeyboard(.interactively)
        .navigationTitle(id != nil ? "Edit recipe" : read != nil ? "Check the recipe" : "New recipe")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(true)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(cancel) {
                    if changed { confirmingDiscard = true } else { leave() }
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Save", action: save).disabled(!canSave)
            }
        }
        .confirmationDialog(
            read != nil ? "Discard the recipe that was read?" : "Discard what you typed?",
            isPresented: $confirmingDiscard, titleVisibility: .visible
        ) {
            Button("Discard", role: .destructive) { leave() }
            Button("Keep editing", role: .cancel) {}
        }
        // A slip of the finger must not lose what was typed.
        .interactiveDismissDisabled(changed)
        .onAppear(perform: load)
    }

    /// Who read it and what to make of that, with what was not certain.
    private func readSection(_ read: ScanRead) -> some View {
        let reader = recipes.modelName(read.scanned.model)
        return Section {
            Label {
                Text(read.kind == .dish
                    ? "\(reader) suggests this from the photo: a guess at how the dish is made, not the recipe it was cooked from. Correct what you know better."
                    : "\(reader) read this. Check it against the original before you save: amounts above all.")
                    .font(.footnote)
            } icon: {
                Image(systemName: read.kind == .dish ? "sparkles" : "text.viewfinder")
            }
            if read.kind == .link, let link = linkOf(read.scanned.typed.source) {
                Link("Original recipe on \(hostName(of: link))", destination: link)
            }
            if !read.scanned.unclear.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Not certain:").font(.footnote.weight(.semibold))
                    ForEach(Array(read.scanned.unclear.enumerated()), id: \.offset) { _, what in
                        Text("• \(what)").font(.footnote)
                    }
                }
                .foregroundStyle(.orange)
            }
        }
        .listRowBackground(Color.mysync.opacity(0.08))
    }

    /// What goes into it: a line each, and headings over groups of them.
    private var ingredientsSection: some View {
        Section {
            ForEach($draft.lines) { $line in
                if line.heading {
                    TextField("Heading", text: $line.what)
                        .font(.subheadline.weight(.semibold))
                        .textInputAutocapitalization(.sentences)
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 8) {
                            TextField("Amount", text: $line.amount)
                                .keyboardType(.numbersAndPunctuation)
                                .frame(width: 70)
                            TextField("Unit", text: $line.unit)
                                .frame(width: 60)
                            TextField("Ingredient", text: $line.what)
                        }
                        TextField("Note", text: $line.note)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 2)
                }
            }
            .onDelete { draft.lines.remove(atOffsets: $0) }
            .onMove { draft.lines.move(fromOffsets: $0, toOffset: $1) }
            Button { draft.lines.append(Line(heading: false)) } label: { Label("Add an ingredient", systemImage: "plus.circle.fill") }
            Button { draft.lines.append(Line(heading: true)) } label: { Label("Add a heading", systemImage: "text.badge.plus") }
        } header: {
            HStack {
                Text("Ingredients")
                Spacer()
                if draft.lines.count > 1 {
                    Button(editMode == .active ? "Done" : "Reorder") {
                        withAnimation { editMode = editMode == .active ? .inactive : .active }
                    }
                    .font(.footnote)
                    .textCase(nil)
                }
            }
        } footer: {
            Text("An amount is a number, as a fraction too: 1 1/2. Only a number can be worked out for more or fewer at the table.")
        }
    }

    /// Its tags, typed, and the ones other recipes carry to tap.
    private var tagsSection: some View {
        Section {
            TextField("Tags", text: $draft.tags, prompt: Text("Tags, with spaces between"))
            if !offered.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(offered, id: \.self) { tag in
                            Button {
                                draft.tags = (draft.tagList + [tag]).joined(separator: " ")
                            } label: {
                                TagChip(text: tag, systemImage: "plus")
                            }
                            .buttonStyle(.borderless)
                        }
                    }
                }
            }
        }
    }

    private func load() {
        guard !loaded else { return }
        loaded = true
        if let id {
            guard let recipe = recipes.recipe(id) else { return }
            opened = recipe
            draft = Draft(recipe)
            nutrition = recipe.nutrition
        } else if let read {
            draft = Draft(read.scanned.typed)
            nutrition = read.scanned.typed.nutrition
        }
        before = draft
    }

    private func save() {
        guard var typed = draft.typed(estimatedAs: nutrition) else {
            problem = "Servings, minutes and what a serving holds are whole numbers."
            return
        }
        if let id, let opened {
            // What nobody touched here stays as it is now, also when another
            // device has changed it since the form was opened.
            let was = Dictionary(uniqueKeysWithValues: (before.typed(estimatedAs: nutrition).map { fields($0) } ?? []).map { ($0.field, $0.value) })
            let now = fields(typed)
            typed.untouched = now.filter { was[$0.field] == $0.value }.map(\.field)
            // What was changed here and there is said once before it is written over.
            if let current = recipes.recipe(id) {
                let then = Dictionary(uniqueKeysWithValues: fields(opened).map { ($0.field, $0.value) })
                let there = Dictionary(uniqueKeysWithValues: fields(current).map { ($0.field, $0.value) })
                let both = now
                    .filter { !typed.untouched.contains($0.field) && there[$0.field] != then[$0.field] && there[$0.field] != $0.value }
                    .map(\.name)
                    .joined(separator: ", ")
                if !both.isEmpty && both != warned {
                    warned = both
                    problem = "Changed on another device while this form was open: \(both). Save again to keep what is here, or cancel to keep what is there."
                    return
                }
            }
        } else if let read {
            typed.origin = read.kind
        }
        do {
            let stored = try recipes.save(id, typed)
            if id == nil {
                recipes.say("Recipe added.")
                // What the recipe was read from stays with it: the pages, or the dish.
                if let read, keeping {
                    recipes.keepPhotos(with: stored, pictures: read.pictures, role: read.kind == .paper ? .page : .dish)
                }
            } else {
                recipes.say("Recipe saved.")
            }
            saved(stored)
        } catch {
            // What the core will not store, such as a recipe with no title.
            problem = sentence(error)
        }
    }
}

/// One line of the form: what it is, and its number at the other end.
private struct Field: View {
    let label: String
    let prompt: String
    @Binding var text: String

    var body: some View {
        HStack {
            Text(label)
            TextField(prompt, text: $text)
                .keyboardType(.numberPad)
                .multilineTextAlignment(.trailing)
        }
    }
}
