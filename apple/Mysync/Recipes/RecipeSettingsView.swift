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
                Section {
                    Picker("Model", selection: Binding(get: { recipes.settings.model }, set: { recipes.setModel($0) })) {
                        // The model that was chosen is shown for as long as it is:
                        // also one that is gone, or that this device has not heard of.
                        if !recipes.models.contains(where: { $0.id == recipes.settings.model }) {
                            Text(label(recipes.settings.model, recipes.modelName(recipes.settings.model)) + (recipes.settings.modelAvailable ? "" : " (no longer available)"))
                                .tag(recipes.settings.model)
                        }
                        ForEach(recipes.models, id: \.id) { model in
                            Text(label(model.id, model.name)).tag(model.id)
                        }
                        ForEach(recipes.withoutModels, id: \.self) { id in
                            Text(id.hasPrefix("gpt-") ? "ChatGPT · no model available" : "Claude · no model available").tag(id)
                        }
                    }
                    if !recipes.settings.modelAvailable {
                        Text(recipes.models.contains { $0.id.hasPrefix("gpt-") == recipes.usesOpenAI }
                            ? "\(recipes.modelName(recipes.settings.model)) is no longer available. Choose another model to read recipes with."
                            : "This key has no model that can read recipes. Use another key or a model of the other provider.")
                            .font(.footnote).foregroundStyle(.red)
                    }
                } header: {
                    Text("Read by")
                } footer: {
                    Text(recipes.usesOpenAI
                        ? "Smaller models such as mini cost less. Larger ones suit more complex recipes."
                        : "Opus works best for handwriting and identifying dishes. Sonnet costs less, and Haiku suits printed recipes and text.")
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
                    Button {
                        export = JsonFile(data: recipes.exportJson())
                    } label: {
                        Label("Export all recipes", systemImage: "square.and.arrow.up")
                    }
                } header: {
                    Text("Backup")
                } footer: {
                    Text("The export is a readable .json file with every recipe. Photos and API keys are left out. Keep a copy outside this device and your server.")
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
                Text("This provider’s key will be forgotten on all your devices. Your recipes and other keys stay.")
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
            .onChange(of: recipes.usesOpenAI) { _ in
                key = ""
                keyProblem = ""
                done = ""
                confirmingForget = false
            }
            .onChange(of: recipes.settings.language) { changed in
                // Changed on another device while this is open.
                language = changed
            }
        }
        .onAppear { recipes.refreshModels() }
    }

    /// How a model stands in the list: Claude's names say whose they are.
    private func label(_ id: String, _ name: String) -> String {
        id.hasPrefix("gpt-") ? "ChatGPT · \(name)" : name
    }

    /// The selected provider's key: whether one is kept, how it ends, and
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
            Text(recipes.usesOpenAI ? "OpenAI API key" : "API key for Claude")
        } footer: {
            Text(recipes.usesOpenAI
                ? "Use a key from platform.openai.com. OpenAI bills API usage separately from your ChatGPT subscription."
                : "Use a key from the Claude Console (platform.claude.com). Anthropic bills API usage separately from your Claude subscription.")
            Text("Each provider’s key is encrypted and synced across your devices. It is sent to that provider alone: to read a recipe, and to see which models there are.")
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
