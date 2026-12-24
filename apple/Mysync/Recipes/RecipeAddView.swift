import MysyncCore
import PhotosUI
import SwiftUI
import UIKit

/// What a recipe can be read from: as the form calls each, and what it
/// says of it.
private let kinds: [(kind: RecipeOrigin, name: String, about: String)] = [
    (.paper, "Paper", "A recipe on paper. Photos of its pages, in their order: handwritten, printed, a page of a book."),
    (.dish, "Dish", "Use a photo of the finished dish to get a suggested recipe you can adjust."),
    (.text, "Text", "A recipe as text, from anywhere: a message, a page, your own words."),
    (.link, "Link", "Enter a public recipe URL. If the page cannot be read, paste its text instead."),
]

/// A picture chosen to be read, with a small one of it to show.
private struct Chosen: Identifiable {
    let id = UUID()
    let picture: Data
    let small: UIImage?
}

/// Adding a recipe: the model reads it from photos of its pages, from a photo
/// of the dish, from a text or from a link, and the form opens filled in
/// with what it read, to be checked; or it is typed in.
struct RecipeAddView: View {
    @ObservedObject var recipes: RecipesModel
    /// Leaves this form for the settings: for the API key, or for another model.
    let settings: () -> Void
    /// Called with the new recipe's id once it is stored.
    let added: (String) -> Void

    @State private var kind = RecipeOrigin.paper
    /// The pictures to read, in their order.
    @State private var chosen: [Chosen] = []
    @State private var picked: [PhotosPickerItem] = []
    /// How many of the pictures that were picked are still being taken in.
    @State private var taking = 0
    /// The pictures that are being taken in, and those that wait for them:
    /// the last of the batches, which ends when all before it have.
    @State private var takingIn: Task<Void, Never>?
    @State private var shooting = false
    /// What there is to say about the pictures.
    @State private var hint = ""
    @State private var text = ""
    @State private var link = ""
    /// The task waiting for the recipe.
    @State private var asking: Task<Void, Never>?
    @State private var problem = ""
    /// What the model read, for the form.
    @State private var read: ScanRead?
    /// The form is open, on what was read or on nothing.
    @State private var filling = false
    /// Counts the times the form was opened, so that each is a form of its own.
    @State private var round = 0
    @State private var confirmingStop = false
    @Environment(\.dismiss) private var dismiss

    private var photos: Bool { kind == .paper || kind == .dish }
    private var limit: Int { Int(recipeScanPages()) }
    private var busy: Bool { asking != nil }

    var body: some View {
        NavigationStack {
            Form {
                if !recipes.settings.hasKey {
                    Section {
                        Label(recipes.usesOpenAI ? "Reading a recipe needs your own OpenAI API key." : "Reading a recipe needs your own Claude API key.", systemImage: "key")
                            .font(.subheadline)
                        Button("Add it in the settings", action: settings)
                    }
                } else if !recipes.settings.modelAvailable {
                    Section {
                        Label("\(recipes.modelName(recipes.settings.model)) is no longer available.", systemImage: "exclamationmark.triangle")
                            .font(.subheadline)
                        Button("Choose another model in the settings", action: settings)
                    }
                }
                Section {
                    Picker("What to read", selection: $kind) {
                        ForEach(kinds, id: \.kind) { Text($0.name).tag($0.kind) }
                    }
                    .pickerStyle(.segmented)
                    .disabled(busy)
                } footer: {
                    Text(kinds.first { $0.kind == kind }?.about ?? "")
                }
                if photos {
                    picturesSection
                } else if kind == .text {
                    Section {
                        TextField("Paste the recipe here", text: $text, axis: .vertical)
                            .lineLimit(8...)
                            .disabled(busy)
                    }
                } else {
                    Section {
                        TextField("https://", text: $link)
                            .keyboardType(.URL)
                            .textContentType(.URL)
                            .submitLabel(.go)
                            .onSubmit(ask)
                            .disabled(busy)
                    }
                }
                Section {
                    if busy {
                        HStack(spacing: 10) {
                            ProgressView()
                            Text(waitingText).font(.subheadline).foregroundStyle(.secondary)
                        }
                        Button("Stop", role: .destructive, action: stop)
                    } else {
                        Button(action: ask) {
                            Label("Read it", systemImage: "text.viewfinder").fontWeight(.semibold)
                        }
                        .disabled(taking > 0)
                    }
                    if !problem.isEmpty {
                        Text(problem).foregroundStyle(.red)
                    }
                } footer: {
                    let provider = recipes.usesOpenAI ? "OpenAI (api.openai.com)" : "Anthropic (api.anthropic.com)"
                    Text("Reading sends this directly to \(provider) with your API key. Your mysync server does not receive the request.")
                    if recipes.usesOpenAI && kind == .link {
                        Text("OpenAI uses web search to open the page.")
                    }
                }
                Section {
                    Button {
                        open(nil)
                    } label: {
                        Label("Type it in instead", systemImage: "square.and.pencil")
                    }
                    .disabled(busy)
                } footer: {
                    Text("A recipe you type in yourself is sent nowhere but to your own server, encrypted.")
                }
            }
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle("Add a recipe")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        if busy { confirmingStop = true } else { dismiss() }
                    }
                }
            }
            .confirmationDialog("Stop reading?", isPresented: $confirmingStop, titleVisibility: .visible) {
                Button("Stop", role: .destructive) {
                    stop()
                    dismiss()
                }
                Button("Keep waiting", role: .cancel) {}
            }
            .navigationDestination(isPresented: $filling) {
                RecipeForm(
                    recipes: recipes, id: nil, read: read, cancel: "Back",
                    leave: { filling = false },
                    saved: { id in
                        dismiss()
                        added(id)
                    }
                )
                .id(round)
            }
        }
        // A slip of the finger must not lose the pictures, or the answer that is on its way.
        .interactiveDismissDisabled(busy || !chosen.isEmpty || filling)
        .fullScreenCover(isPresented: $shooting) {
            CameraView { image in
                shooting = false
                // As the camera took it, at the weight of a photo.
                guard let picture = image?.jpegData(compressionQuality: 0.92) else { return }
                let taken: [Data?] = [picture]
                takeIn(1) { taken }
            }
            .ignoresSafeArea()
        }
        .onChange(of: picked) { items in
            guard !items.isEmpty else { return }
            picked = []
            takeIn(items.count) {
                // One after the other, as they were chosen. One that cannot be read is none.
                var pictures: [Data?] = []
                for item in items {
                    pictures.append(try? await item.loadTransferable(type: Data.self))
                }
                return pictures
            }
        }
        .onChange(of: kind) { _ in problem = "" }
        .onAppear { recipes.refreshModels() }
        .onDisappear { asking?.cancel() }
    }

    /// The pictures to read, small, each with the way to take it out
    /// again; the ways to add one; and what there is to say about them.
    private var picturesSection: some View {
        Section {
            if !chosen.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 10) {
                        ForEach(Array(chosen.enumerated()), id: \.element.id) { at, each in
                            PhotoThumb(image: each.small)
                                .frame(width: 84, height: 84)
                                .overlay(alignment: .topTrailing) {
                                    Button {
                                        chosen.removeAll { $0.id == each.id }
                                    } label: {
                                        Image(systemName: "xmark.circle.fill")
                                            .font(.title3)
                                            .symbolRenderingMode(.palette)
                                            .foregroundStyle(.white, Color.black.opacity(0.6))
                                    }
                                    .buttonStyle(.borderless)
                                    .padding(2)
                                    .disabled(busy)
                                    .accessibilityLabel("Remove photo \(at + 1)")
                                }
                                .accessibilityLabel("Photo \(at + 1)")
                        }
                    }
                    .padding(.vertical, 4)
                }
            }
            if chosen.count + taking < limit {
                // The pages are read in the order they are chosen in, and the picker numbers them so.
                PhotosPicker(selection: $picked, maxSelectionCount: limit - chosen.count - taking, selectionBehavior: .ordered, matching: .images) {
                    Label(chosen.isEmpty ? (kind == .dish ? "Choose a photo" : "Choose photos") : "Add more photos", systemImage: "photo.on.rectangle")
                }
                .disabled(busy)
                if CameraView.available {
                    Button {
                        shooting = true
                    } label: {
                        Label("Take a photo", systemImage: "camera")
                    }
                    .disabled(busy)
                }
            }
            if taking > 0 {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Taking in \(howManyPhotos(taking))…").foregroundStyle(.secondary)
                }
            }
            TextField(
                kind == .dish ? "What it is, if you know (optional)" : "Anything to say about it (optional)",
                text: $hint, axis: .vertical
            )
            .textInputAutocapitalization(.sentences)
            .disabled(busy)
        } footer: {
            Text("\(limit) photos are read at once at most. " + (kind == .dish ? "For example: a Thai green curry, with tofu." : "For example: my aunt’s handwriting; the amounts are in ounces."))
        }
    }

    private var waitingText: String {
        let model = recipes.modelName(recipes.settings.model)
        return kind == .link
            ? "\(model) is fetching the page and reading it. This can take a minute or two…"
            : "\(model) is reading. This can take a minute…"
    }

    /// Takes pictures in: puts them with those to read, each with a small
    /// one of it to show. `count` of them are on their way, from the
    /// library or from the camera, and `pictures` fetches them.
    ///
    /// One batch at a time, each after the one before it: a page that has
    /// to come from iCloud first is not overtaken by one that is on the
    /// phone, chosen after it. The pages are sent to be read in the order
    /// they stand in here, and that is the order they were chosen in.
    private func takeIn(_ count: Int, _ pictures: @escaping () async -> [Data?]) {
        taking += count
        let before = takingIn
        takingIn = Task {
            await before?.value
            var unread = 0
            for picture in await pictures() {
                guard let picture else {
                    unread += 1
                    taking -= 1
                    continue
                }
                let small = await Task.detached { smallPicture(from: picture, side: 240, limit: 64 * 1024) }.value
                taking -= 1
                if chosen.count < limit { chosen.append(Chosen(picture: picture, small: small.flatMap { UIImage(data: $0) })) }
            }
            if unread > 0 { problem = unread == 1 ? "A picture could not be read." : "\(unread) pictures could not be read." }
        }
    }

    /// Opens the form: on what was read, or empty.
    private func open(_ read: ScanRead?) {
        self.read = read
        round += 1
        filling = true
    }

    /// Have the selected model fill in the form.
    private func ask() {
        guard !busy else { return }
        problem = ""
        if photos && chosen.isEmpty {
            problem = kind == .dish ? "Choose a photo of the dish first." : "Choose the photos of the recipe first."
            return
        }
        let kind = kind
        let pictures = photos ? chosen.map(\.picture) : []
        let said = photos ? hint : kind == .text ? text : link
        let model = recipes.settings.model
        asking = Task {
            do {
                var scanned = try await recipes.scan(source: kind, text: said, pictures: pictures, model: model)
                guard !Task.isCancelled else { return }
                // The page the recipe is from is where it is from, where it does not say so itself.
                if kind == .link, scanned.typed.source.isEmpty {
                    scanned.typed.source = said.trimmingCharacters(in: .whitespaces)
                }
                asking = nil
                open(ScanRead(scanned: scanned, pictures: pictures, kind: kind))
            } catch {
                // Stopped by the cook: nothing to say.
                guard !Task.isCancelled, !(error is CancellationError) else { return }
                asking = nil
                problem = sentence(error)
            }
        }
    }

    private func stop() {
        asking?.cancel()
        asking = nil
        problem = ""
    }
}
