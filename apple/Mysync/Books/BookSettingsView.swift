import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

/// Ratings, import and export, and the way to the account.
struct BookSettingsView: View {
    @ObservedObject var books: BooksModel
    let signOut: () -> Void

    /// What was just done.
    @State private var done = ""
    /// The copy of all books about to be saved, while the system asks where.
    @State private var export: JsonFile?
    @State private var choosingFile = false
    @State private var found: FoundBooks?
    @State private var importProblem: String?
    @Environment(\.dismiss) private var dismiss

    private let coverPrivacy = "Open Library receives each ISBN or, if needed, the title and author. A match may show a different edition."

    var body: some View {
        NavigationStack {
            Form {
                if !done.isEmpty {
                    Section {
                        Label(done, systemImage: "checkmark.circle.fill").foregroundStyle(Color.mysync)
                    }
                }
                Section {
                    Toggle("Half stars", isOn: Binding(get: { books.halfStars }, set: { books.setHalfStars($0) }))
                } header: {
                    Text("Rating")
                } footer: {
                    Text("Lets a book be given half a star: three and a half. Applies to all your devices. Turned off again, the half stars your books have stay.")
                }
                Section {
                    Button { choosingFile = true } label: {
                        Label("Import books", systemImage: "square.and.arrow.down")
                    }
                    .fileImporter(isPresented: $choosingFile, allowedContentTypes: [.commaSeparatedText, .plainText]) { result in
                        switch result {
                        case let .success(url): read(url)
                        case let .failure(error) where (error as? CocoaError)?.code == .userCancelled: break
                        case let .failure(error): importProblem = words(error)
                        }
                    }
                } header: {
                    Text("Goodreads")
                } footer: {
                    Text("Choose a Goodreads CSV export. Custom shelves become tags. Reviews and private notes go into book notes. Existing books stay unchanged.")
                }
                Section {
                    if books.findingCovers {
                        Button("Stop finding covers") { books.stopFindingCovers() }
                    } else {
                        Button { books.findCovers() } label: {
                            Label("Find missing covers", systemImage: "photo.on.rectangle")
                        }
                        .disabled(!books.needsCovers)
                    }
                    if !books.coverProgress.isEmpty {
                        Text(books.coverProgress).font(.footnote)
                    } else if !books.needsCovers {
                        Text("No imported books need covers.").font(.footnote)
                    }
                } header: {
                    Text("Covers for imported books")
                } footer: {
                    Text(coverPrivacy + " Keep MyBooks open while it checks. Existing covers stay unchanged.")
                }
                Section {
                    Button {
                        export = JsonFile(data: books.exportJson())
                    } label: {
                        Label("Export all books", systemImage: "square.and.arrow.up")
                    }
                } header: {
                    Text("Backup")
                } footer: {
                    Text("The export is a .json file with every book, its readings and its quotes, readable without mysync. Covers and photos are left out, and the file is not encrypted; keep one somewhere that is not this device or your server.")
                }
                Section {
                    NavigationLink {
                        AccountView(
                            account: books.account,
                            info: books.info,
                            warning: signOutWarning(unsent: books.unsent, kept: "books"),
                            signOut: signOut
                        )
                    } label: {
                        Label("Account", systemImage: "person.crop.circle")
                    }
                } footer: {
                    Text("Password, two-step sign-in and signing out, for all the mysync apps alike.")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .fileExporter(
                isPresented: Binding(get: { export != nil }, set: { if !$0 { export = nil } }),
                document: export,
                contentType: .json,
                defaultFilename: "mybooks-\(Date().formatted(.iso8601.year().month().day()))"
            ) { result in
                switch result {
                case .success: finished("Exported \(howManyBooks(books.exportCount)). The file is not encrypted: keep it somewhere safe.")
                case let .failure(error) where (error as? CocoaError)?.code == .userCancelled: break
                case let .failure(error): finished("The export could not be saved (\(error.localizedDescription)).")
                }
            }
            .alert(found?.summary.headline ?? "", isPresented: Binding(get: { found != nil }, set: { if !$0 { found = nil } }), presenting: found) { found in
                if found.summary.fresh > 0 {
                    Button(found.summary.action) { bringIn(found.file, withCovers: false) }
                    if !books.findingCovers {
                        Button("Import and find covers") { bringIn(found.file, withCovers: true) }
                    }
                }
                Button(found.summary.fresh > 0 ? "Cancel" : "OK", role: .cancel) {}
            } message: { found in
                let explain = found.summary.fresh > 0 && !books.findingCovers
                Text((found.summary.facts + (explain ? ["If you choose to find covers, " + coverPrivacy] : [])).joined(separator: "\n"))
            }
            .alert("That did not work", isPresented: Binding(get: { importProblem != nil }, set: { if !$0 { importProblem = nil } })) {
                Button("OK") {}
            } message: {
                Text(importProblem ?? "")
            }
        }
    }

    private func bringIn(_ file: BookFile, withCovers: Bool) {
        do {
            let added = try books.importBooks(file, withCovers: withCovers)
            finished("Imported \(howManyBooks(added)).")
        } catch {
            importProblem = words(error)
        }
    }

    /// What is in the file is the core's to say.
    private func read(_ url: URL) {
        Task {
            do {
                let file = try await Task.detached {
                    // A file from the Files app is only readable between these two calls.
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    let data = try Data(contentsOf: url, options: .mappedIfSafe)
                    guard data.count <= 16 * 1024 * 1024 else {
                        throw NSError(domain: "Mybooks", code: 1, userInfo: [NSLocalizedDescriptionKey: "Choose a CSV file of 16 MB or less."])
                    }
                    return try readBooks(file: data)
                }.value
                found = FoundBooks(file: file, summary: books.importSummary(file))
            } catch {
                importProblem = words(error)
            }
        }
    }

    private func finished(_ text: String) {
        withAnimation { done = text }
    }
}

private struct FoundBooks {
    let file: BookFile
    let summary: ImportSummary
}

/// The deleted books, and the quotes that were deleted on their own. They
/// stay until the bin is emptied, which is the only thing in the app that
/// deletes for good.
struct BookBinView: View {
    @ObservedObject var books: BooksModel
    @State private var confirming = false
    @Environment(\.dismiss) private var dismiss

    private var empty: Bool { books.bin.isEmpty && books.quoteBin.isEmpty }

    /// "2 books and 1 quote", for the question before they go.
    private var holds: String {
        var parts: [String] = []
        if !books.bin.isEmpty { parts.append(howManyBooks(books.bin.count)) }
        if !books.quoteBin.isEmpty { parts.append(howManyQuotes(books.quoteBin.count)) }
        return parts.joined(separator: " and ")
    }

    var body: some View {
        NavigationStack {
            List {
                if !books.bin.isEmpty {
                    Section("Books") {
                        ForEach(books.bin, id: \.id) { book in
                            HStack {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(book.title)
                                    if !book.authors.isEmpty {
                                        Text(byline(book.authors)).font(.subheadline).foregroundStyle(.secondary)
                                    }
                                    if book.quotes + book.photos > 0 {
                                        Text("With \(with(book))").font(.footnote).foregroundStyle(.secondary)
                                    }
                                }
                                Spacer()
                                Button("Restore") { books.restore(book.id) }
                                    .buttonStyle(.bordered)
                            }
                        }
                    }
                }
                if !books.quoteBin.isEmpty {
                    Section("Quotes") {
                        ForEach(books.quoteBin, id: \.id) { quote in
                            HStack {
                                QuoteText(quote: quote, source: true)
                                Spacer()
                                Button("Restore") { books.restoreQuote(quote.id) }
                                    .buttonStyle(.bordered)
                            }
                        }
                    }
                }
                Section {
                } footer: {
                    Text(empty ? "The bin is empty." : "Books and quotes stay here until you empty the bin. A book comes back with its quotes, its cover and its photos.")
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
                        .disabled(empty)
                }
            }
            .confirmationDialog("Delete \(holds) for good?", isPresented: $confirming, titleVisibility: .visible) {
                Button("Empty bin", role: .destructive) {
                    books.emptyBin()
                    dismiss()
                }
            } message: {
                Text("A book goes with its quotes, its cover and its photos. This cannot be undone.")
            }
        }
    }

    /// "2 quotes and 1 photo": what goes and comes back with a book.
    private func with(_ book: Book) -> String {
        var parts: [String] = []
        if book.quotes > 0 { parts.append(howManyQuotes(book.quotes)) }
        if book.photos > 0 { parts.append(howManyPhotos(book.photos)) }
        return parts.joined(separator: " and ")
    }
}
