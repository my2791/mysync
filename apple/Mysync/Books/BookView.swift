import MysyncCore
import PhotosUI
import SwiftUI

/// The quote whose form is open; without a quote, a new one. (A sheet wants
/// something with an id.)
struct Quoting: Identifiable {
    /// The book it is out of.
    let book: String
    let quote: String?

    var id: String { quote ?? "" }
}

/// One book: what it is, where it stands and what can be done about that,
/// how it was rated, the notes on it, the photos kept with it, when it was
/// read and the quotes kept out of it.
struct BookView: View {
    @ObservedObject var books: BooksModel
    let id: String
    /// Opens another place on top of this book: the list of one of its genres.
    let show: (Place) -> Void
    /// Takes this book off the screen: it was deleted, here or elsewhere.
    let close: () -> Void

    @State private var editing = false
    @State private var quoting: Quoting?
    @State private var paging = false
    @State private var page = ""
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
        let book = books.book(id).flatMap { $0.trashedAt == nil ? $0 : nil }
        List {
            if let book {
                if book.conflictOf != nil {
                    Section {
                        Label {
                            Text("**Conflict copy.** This book was changed on two devices at once. This is the version from this device; the other book has the other one. Keep the right one and delete the other.")
                                .font(.footnote)
                        } icon: {
                            Image(systemName: "arrow.triangle.branch")
                        }
                        .foregroundStyle(.orange)
                        .listRowBackground(Color.orange.opacity(0.12))
                    }
                }
                head(book)
                standing(book)
                Section {
                    StarPicker(rating: book.rating, halves: books.halfStars) { stars in books.rate(id, stars) }
                } header: {
                    Text("Rating")
                } footer: {
                    if books.halfStars { Text("Tap a star again for half of it.") }
                }
                if !book.notes.isEmpty {
                    Section("Notes") {
                        Text(book.notes).textSelection(.enabled)
                    }
                }
                photos(of: book)
                quotes(of: book)
                if !book.readings.isEmpty {
                    Section {
                        ForEach(book.readings, id: \.id) { reading in
                            Label(said(reading), systemImage: reading.done ? "checkmark.circle" : "book")
                        }
                    } header: {
                        Text("Readings")
                    } footer: {
                        Text("Edit changes the days, or takes a reading away.")
                    }
                }
                if !book.isbn.isEmpty {
                    Section {
                        HStack {
                            Text("ISBN")
                            Spacer()
                            Text(book.isbn).foregroundStyle(.secondary).textSelection(.enabled)
                        }
                    }
                }
                Section {
                } footer: {
                    Text("Added \(stamp(book.createdAt)). Changed \(stamp(book.updatedAt)).")
                }
            }
        }
        .navigationTitle(book?.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) { BooksStatus(books: books) }
        .animation(.default, value: books.said ?? books.status)
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button("Edit") { editing = true }
                Menu {
                    Button(role: .destructive) {
                        books.trash(id)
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
            BookEditView(books: books, id: id)
        }
        .sheet(item: $quoting) { quoting in
            QuoteEditView(books: books, book: quoting.book, id: quoting.quote)
        }
        .sheet(item: $viewing) { viewing in
            PhotoViewer(books: books, ids: viewing.photos, start: viewing.at)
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
        .alert("Read to page", isPresented: $paging) {
            TextField("Page", text: $page).keyboardType(.numberPad)
            Button("Save", action: savePage)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Leave it empty for no page.")
        }
        .alert("That did not work", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
            Button("OK") {}
        } message: {
            Text(problem ?? "")
        }
        .onChange(of: book == nil) { gone in
            // Deleted, here or on another device.
            if gone { close() }
        }
    }

    /// What the book is: its cover, what it is called, who wrote it, its
    /// genres, each the way to the other books of it, and its tags.
    private func head(_ book: Book) -> some View {
        Section {
            HStack(alignment: .top, spacing: 16) {
                CoverView(image: books.cover(of: book), width: 92)
                VStack(alignment: .leading, spacing: 6) {
                    Text(book.title).font(.title3.weight(.semibold))
                    if !book.authors.isEmpty {
                        Text(byline(book.authors)).foregroundStyle(.secondary)
                    }
                    if !facts(book).isEmpty {
                        Text(facts(book)).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            .padding(.vertical, 4)
            if !book.genres.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(book.genres, id: \.self) { genre in
                            Button {
                                // One genre, however this book writes it.
                                show(.genre(books.genreNamed(genre)))
                            } label: {
                                TagChip(text: genre, systemImage: genreImage)
                            }
                            .buttonStyle(.borderless)
                            .accessibilityHint("Shows the books of this genre")
                        }
                    }
                }
            }
            if !book.tags.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(book.tags, id: \.self) { tag in TagChip(text: tag) }
                    }
                }
            }
        }
    }

    /// Where the book stands, and what can be done about that.
    @ViewBuilder
    private func standing(_ book: Book) -> some View {
        Section {
            switch book.status {
            case .want:
                Label(shelfName(.want), systemImage: "bookmark")
                Button("Start reading") { books.start(book) }
                Button("Already read") { books.alreadyRead(book) }
            case .reading:
                VStack(alignment: .leading, spacing: 6) {
                    Label(progress(of: book) ?? shelfName(.reading), systemImage: "book")
                    if let at = book.page, let pages = book.pages, pages > 0 {
                        ProgressView(value: min(Double(at), Double(pages)), total: Double(pages))
                    }
                }
                .padding(.vertical, 2)
                Button("Read to page…") {
                    page = book.page.map { String($0) } ?? ""
                    paging = true
                }
                Button("Finished") { books.finish(book) }
                Button("Put back") { books.putBack(book) }
            case .read:
                Label(readText(book), systemImage: "checkmark.circle")
                Button("Read again") { books.start(book) }
            }
        }
    }

    /// The photos kept with the book, small, each opening the photo itself;
    /// and the ways to add one: from the library, or with the camera.
    @ViewBuilder
    private func photos(of book: Book) -> some View {
        let kept = books.photos(of: book.id)
        Section {
            if !kept.isEmpty {
                PhotoGrid(books: books, photos: kept) { at in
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
            if books.sendingPhotos + waiting > 0 {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Sending \(howManyPhotos(books.sendingPhotos + waiting))…").foregroundStyle(.secondary)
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
                try await books.addPhoto(to: id, picture: picture)
            } catch {
                failed += 1
                why = photoProblem(error)
            }
        }
        report(all: items.count, failed: failed, why: why)
    }

    /// Keeps one picture with this book: the one the camera took.
    private func add(_ picture: Data) async {
        do {
            try await books.addPhoto(to: id, picture: picture)
            report(all: 1, failed: 0, why: "")
        } catch {
            report(all: 1, failed: 1, why: photoProblem(error))
        }
    }

    /// Says how adding photos went.
    private func report(all: Int, failed: Int, why: String) {
        if failed == 0 {
            books.say(all == 1 ? "Photo added." : "\(all) photos added.")
        } else {
            problem = all == 1 ? why : "\(failed) of \(all) photos were not added. \(why)"
        }
    }

    /// The quotes kept out of the book: tapped to change, swiped away.
    @ViewBuilder
    private func quotes(of book: Book) -> some View {
        Section("Quotes") {
            ForEach(books.quotes(of: book.id), id: \.id) { quote in
                Button {
                    quoting = Quoting(book: book.id, quote: quote.id)
                } label: {
                    QuoteText(quote: quote, source: false)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .swipeActions {
                    Button(role: .destructive) {
                        books.trashQuote(quote.id)
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                }
            }
            Button {
                quoting = Quoting(book: book.id, quote: nil)
            } label: {
                Label("Add a quote", systemImage: "plus")
            }
        }
    }

    /// Who brought it out, when, how long it is and in which language, in one line.
    private func facts(_ book: Book) -> String {
        var parts = [book.publisher, book.year].filter { !$0.isEmpty }
        if let pages = book.pages, pages > 0 { parts.append("\(pages) pages") }
        if !book.language.isEmpty { parts.append(book.language) }
        return parts.joined(separator: " · ")
    }

    /// "Read", when it was last finished, and how often when more than once.
    private func readText(_ book: Book) -> String {
        var text = shelfName(.read)
        if let finished = book.finished { text = "Finished \(Day.when(finished))" }
        if book.timesRead > 1 { text += " · read \(book.timesRead) times" }
        return text
    }

    /// One reading in words: from when to when, as far as the days are known.
    private func said(_ reading: BookReading) -> String {
        if !reading.done {
            return reading.start.isEmpty ? "Being read" : "Started \(Day.long(reading.start))"
        }
        if !reading.start.isEmpty && !reading.finish.isEmpty {
            return "\(Day.long(reading.start)) – \(Day.long(reading.finish))"
        }
        if !reading.finish.isEmpty { return "Finished \(Day.long(reading.finish))" }
        if !reading.start.isEmpty { return "Started \(Day.long(reading.start)), finished" }
        return "Read, the days not noted"
    }

    private func stamp(_ milliseconds: Int64) -> String {
        Date(timeIntervalSince1970: Double(milliseconds) / 1000).formatted(date: .abbreviated, time: .omitted)
    }

    private func savePage() {
        let digits = page.trimmingCharacters(in: .whitespaces)
        do {
            if digits.isEmpty {
                try books.setPage(id, nil)
            } else if let number = UInt32(digits) {
                try books.setPage(id, number)
            } else {
                problem = "A page is a number."
            }
        } catch {
            // What the core refuses, such as a page the book does not have.
            problem = sentence(error)
        }
    }
}

/// A quote to read: what it says, and where it is from.
struct QuoteText: View {
    let quote: BookQuote
    /// Whether to name the book too: where quotes of more than one are shown.
    let source: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(quote.text)
            if !from.isEmpty {
                Text(from).font(.footnote).foregroundStyle(.secondary)
            }
            if quote.conflictOf != nil {
                Label("Conflict copy", systemImage: "arrow.triangle.branch")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.orange)
            }
        }
        .padding(.vertical, 2)
    }

    /// "The Leopard, Giuseppe Tomasi di Lampedusa · p. 214"; the page alone under its book.
    private var from: String {
        var parts: [String] = []
        if source {
            let book = [quote.bookTitle, quote.bookBy].filter { !$0.isEmpty }.joined(separator: ", ")
            if !book.isEmpty { parts.append(book) }
        }
        if !quote.page.isEmpty {
            // A page as a number is said as one; "ch. 3" says itself.
            parts.append(quote.page.allSatisfy(\.isNumber) ? "p. \(quote.page)" : quote.page)
        }
        return parts.joined(separator: " · ")
    }
}

/// The form a quote is written down on: a new one, or one being changed.
struct QuoteEditView: View {
    @ObservedObject var books: BooksModel
    /// The book it is out of.
    let book: String
    /// The quote being changed; nil for a new one.
    let id: String?

    @State private var text = ""
    @State private var page = ""
    /// What the form started with, to tell whether anything was typed.
    @State private var before = ["", ""]
    @State private var problem = ""
    @State private var confirmingDiscard = false
    @Environment(\.dismiss) private var dismiss

    private var changed: Bool { [text, page] != before }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("What it says", text: $text, axis: .vertical)
                        .lineLimit(4...)
                }
                Section {
                    TextField("Page", text: $page)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } footer: {
                    Text("Where it is in the book, if you like: 214, xii, ch. 3.")
                }
                if !problem.isEmpty {
                    Section { Text(problem).foregroundStyle(.red) }
                }
                if let id {
                    Section {
                        Button("Delete quote", role: .destructive) {
                            books.trashQuote(id)
                            dismiss()
                        }
                    }
                }
            }
            .navigationTitle(id == nil ? "New quote" : "Quote")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        if changed { confirmingDiscard = true } else { dismiss() }
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save", action: save).disabled(!changed)
                }
            }
            .confirmationDialog("Discard what you typed?", isPresented: $confirmingDiscard, titleVisibility: .visible) {
                Button("Discard", role: .destructive) { dismiss() }
                Button("Keep editing", role: .cancel) {}
            }
        }
        // A slip of the finger must not lose what was typed.
        .interactiveDismissDisabled(changed)
        .onAppear {
            guard let id, let quote = books.quote(id) else { return }
            (text, page) = (quote.text, quote.page)
            before = [text, page]
        }
    }

    private func save() {
        do {
            try books.saveQuote(id, book: book, text: text, page: page)
            books.say(id == nil ? "Quote added." : "Quote saved.")
            dismiss()
        } catch {
            // What the core will not store, such as a quote with no words.
            problem = sentence(error)
        }
    }
}
