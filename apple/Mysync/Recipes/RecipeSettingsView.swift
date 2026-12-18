import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

/// The API key recipes are read with, the language they are written in,
/// which model reads them, a copy of all recipes, and the way to the account.
struct RecipeSettingsView: View {
    @ObservedObject var recipes: RecipesModel
    let signOut: () -> Void

    /// What was just done.
    @State private var done = ""
    /// A key as it is being typed or pasted. It is not shown, and it is
    /// gone from here once it is kept.
    @State private var key = ""
    @State private var keyProblem = ""
    @State private var language = ""
    @State private var languageProblem = ""
    @State private var confirmingForget = false
    /// The copy of all recipes about to be saved, while the system asks where.
    @State private var export: JsonFile?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                if !done.isEmpty {
                    Section {
                        Label(done, systemImage: "checkmark.circle.fill").foregroundStyle(Color.mysync)
                    }
                }
                keySection
                Section {
                    TextField("English", text: $language)
                        .textInputAutocapitalization(.words)
                        .submitLabel(.done)
                        .onSubmit(saveLanguage)
                    if language.trimmingCharacters(in: .whitespaces) != recipes.settings.language {
                        Button("Use this language", action: saveLanguage)
                            .disabled(language.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    if !languageProblem.isEmpty {
                        Text(languageProblem).font(.footnote).foregroundStyle(.red)
                    }
                } header: {
                    Text("Language")
                } footer: {
                    Text("Every recipe is written in this language when it is read, whatever language it was in. Recipes you already have stay as they are.")
                }
                Section {
                    Picker("Model", selection: Binding(get: { recipes.settings.model }, set: { recipes.setModel($0) })) {
                        ForEach(recipeModels(), id: \.id) { Text($0.name).tag($0.id) }
                    }
                } header: {
                    Text("Read by")
                } footer: {
                    Text("Opus reads handwriting and guesses dishes best, at roughly 5 cents a recipe; Sonnet at roughly 3; Haiku well under one, and best kept for printed recipes and text. Anthropic bills your API key for it.")
                }
                Section {
                    Button {
                        export = JsonFile(data: recipes.exportJson())
                    } label: {
                        Label("Export all recipes", systemImage: "square.and.arrow.up")
                    }
                } header: {
                    Text("Backup")
                } footer: {
                    Text("The export is a .json file with every recipe, readable without mysync. Photos are left out, and so is the API key. The file is not encrypted; keep one somewhere that is not this device or your server.")
                }
                Section {
                    NavigationLink {
                        AccountView(
                            account: recipes.account,
                            info: recipes.info,
                            warning: signOutWarning(unsent: recipes.unsent, kept: "recipes"),
                            signOut: signOut
                        )
                    } label: {
                        Label("Account", systemImage: "person.crop.circle")
                    }
                } footer: {
                    Text("Password, two-step sign-in and signing out, for all the mysync apps alike.")
                }
            }
            .autocorrectionDisabled()
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .confirmationDialog("Forget the API key?", isPresented: $confirmingForget, titleVisibility: .visible) {
                Button("Forget the key", role: .destructive, action: forgetKey)
            } message: {
                Text("It is forgotten on all your devices. Recipes cannot be read from photos, texts or links until a key is kept again; the recipes you have stay.")
            }
            .fileExporter(
                isPresented: Binding(get: { export != nil }, set: { if !$0 { export = nil } }),
                document: export,
                contentType: .json,
                defaultFilename: "myrecipes-\(Date().formatted(.iso8601.year().month().day()))"
            ) { result in
                switch result {
                case .success: finished("Exported \(howManyRecipes(recipes.counts.recipes)). The file is not encrypted: keep it somewhere safe.")
                case let .failure(error) where (error as? CocoaError)?.code == .userCancelled: break
                case let .failure(error): finished("The export could not be saved (\(error.localizedDescription)).")
                }
            }
            .onAppear { language = recipes.settings.language }
            .onChange(of: recipes.settings.language) { changed in
                // Changed on another device while this is open.
                language = changed
            }
        }
    }

    /// The key Claude is asked with: whether one is kept, how it ends, and
    /// the way to keep another or to forget it.
    private var keySection: some View {
        Section {
            if recipes.settings.hasKey {
                Label("A key is kept: it ends in \(recipes.settings.keyEnding).", systemImage: "key.fill")
                    .font(.subheadline)
            } else {
                Label("No key yet.", systemImage: "key").font(.subheadline).foregroundStyle(.secondary)
            }
            SecureField(recipes.settings.hasKey ? "Another key" : "API key", text: $key)
                .textContentType(.password)
                .textInputAutocapitalization(.never)
                .submitLabel(.done)
                .onSubmit(keepKey)
            if !key.trimmingCharacters(in: .whitespaces).isEmpty {
                Button("Keep this key", action: keepKey)
            }
            if !keyProblem.isEmpty {
                Text(keyProblem).font(.footnote).foregroundStyle(.red)
            }
            if recipes.settings.hasKey {
                Button("Forget the key", role: .destructive) { confirmingForget = true }
            }
        } header: {
            Text("API key for Claude")
        } footer: {
            Text("Recipes are read by Claude, with a key of your own from the Claude Console (platform.claude.com): a Claude subscription alone does not come with one. The key is kept with your account, encrypted like your recipes, so that every device of yours has it and your mysync server cannot read it. It is sent to Anthropic alone, with what is to be read.")
        }
    }

    private func keepKey() {
        let typed = key.trimmingCharacters(in: .whitespaces)
        guard !typed.isEmpty else { return }
        do {
            try recipes.setKey(typed)
            key = ""
            keyProblem = ""
            finished("The key is kept.")
        } catch {
            // What is no key, such as two lines of text.
            keyProblem = sentence(error)
        }
    }

    private func forgetKey() {
        do {
            try recipes.setKey("")
            key = ""
            keyProblem = ""
            finished("The key is forgotten.")
        } catch {
            keyProblem = sentence(error)
        }
    }

    private func saveLanguage() {
        let typed = language.trimmingCharacters(in: .whitespaces)
        guard typed != recipes.settings.language else { return }
        do {
            try recipes.setLanguage(typed)
            languageProblem = ""
            finished("Recipes are read into \(recipes.settings.language) from now on.")
        } catch {
            // What the core will not take, such as no language at all.
            languageProblem = sentence(error)
        }
    }

    private func finished(_ text: String) {
        withAnimation { done = text }
    }
}
