import MysyncCore
import SwiftUI

/// Adding a book: it is looked up by its ISBN or its title, and the form
/// opens filled in with what Open Library knows; or it is typed in.
struct BookAddView: View {
    @ObservedObject var books: BooksModel
    /// Called with the new book's id once it is stored.
    let added: (String) -> Void

    @State private var typed = ""
    @State private var looking = false
    /// What Open Library found for what was last asked; nil before anything was.
    @State private var found: [FoundBook]?
    @State private var problem = ""
    /// The form is open, on the book that was chosen or on nothing.
    @State private var filling = false
    @State private var chosen: FoundBook?
    /// Counts the times the form was opened, so that each is a form of its own.
    @State private var round = 0
    @FocusState private var typing: Bool
    @Environment(\.dismiss) private var dismiss

    private var asked: String { typed.trimmingCharacters(in: .whitespaces) }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    TextField("ISBN, or words of the title", text: $typed)
                        .focused($typing)
                        .submitLabel(.search)
                        .onSubmit(lookUp)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    Button(action: lookUp) {
                        HStack {
                            Label("Look up", systemImage: "magnifyingglass")
                            Spacer()
                            if looking { ProgressView() }
                        }
                    }
                    .disabled(looking || asked.isEmpty)
                } footer: {
                    Text("Looking a book up sends what you typed here to openlibrary.org and nothing else. The cover of the book you then choose is fetched from there too.")
                }
                if !problem.isEmpty {
                    Section { Text(problem).foregroundStyle(.red) }
                }
                if let found {
                    Section("Open Library") {
                        ForEach(Array(found.enumerated()), id: \.offset) { _, book in
                            Button {
                                open(book)
                            } label: {
                                FoundRow(book: book)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                        if found.isEmpty {
                            Text("Open Library knows no such book.").foregroundStyle(.secondary)
                        }
                    }
                }
                Section {
                    Button {
                        open(nil)
                    } label: {
                        Label("Type it in", systemImage: "square.and.pencil")
                    }
                } footer: {
                    Text("A book you type in yourself is looked up nowhere.")
                }
            }
            .navigationTitle("Add a book")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
            .navigationDestination(isPresented: $filling) {
                BookForm(
                    books: books, id: nil, found: chosen, cancel: "Back",
                    leave: { filling = false },
                    saved: { id in
                        dismiss()
                        added(id)
                    }
                )
                .id(round)
            }
        }
        .onAppear { typing = true }
    }

    /// Opens the form: on a book that was found, or empty.
    private func open(_ book: FoundBook?) {
        chosen = book
        round += 1
        filling = true
    }

    private func lookUp() {
        let asked = self.asked
        guard !looking, !asked.isEmpty else { return }
        problem = ""
        looking = true
        Task {
            do {
                found = try await books.lookUp(asked)
            } catch {
                // Nothing typed that can be asked, or Open Library not reached.
                found = nil
                problem = sentence(error)
            }
            looking = false
        }
    }
}

/// A book Open Library found: what tells it from the others it found.
private struct FoundRow: View {
    let book: FoundBook

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(book.title).font(.headline)
            if !book.authors.isEmpty {
                Text(byline(book.authors)).font(.subheadline).foregroundStyle(.secondary)
            }
            if !facts.isEmpty {
                Text(facts).font(.footnote).foregroundStyle(.secondary)
            }
            if book.known != nil {
                Label("Already in your books", systemImage: "checkmark.circle")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Color.mysync)
            }
        }
        .padding(.vertical, 2)
    }

    private var facts: String {
        var parts = [book.publisher, book.year].filter { !$0.isEmpty }
        if let pages = book.pages, pages > 0 { parts.append("\(pages) pages") }
        if !book.language.isEmpty { parts.append(book.language) }
        if !book.genres.isEmpty { parts.append(book.genres.joined(separator: ", ")) }
        return parts.joined(separator: " · ")
    }
}
