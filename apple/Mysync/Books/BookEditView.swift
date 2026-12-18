import MysyncCore
import PhotosUI
import SwiftUI
import UIKit

/// One name in the form's list of authors.
private struct Name: Identifiable, Equatable {
    let id = UUID()
    var text = ""

    static func == (a: Name, b: Name) -> Bool { a.text == b.text }
}

/// One reading in the form: a day is a date and whether it is known.
private struct Line: Identifiable, Equatable {
    let id = UUID()
    /// What the core calls it; empty for one added here.
    var name = ""
    var hasStart = false
    var start = Date()
    var done = false
    var hasFinish = false
    var finish = Date()

    /// One added here: read on days nobody noted, or started today.
    init(done: Bool) {
        self.done = done
        hasStart = !done
    }

    init(_ reading: BookReading) {
        name = reading.id
        done = reading.done
        if let day = Day.date(reading.start) {
            hasStart = true
            start = day
        }
        if let day = Day.date(reading.finish) {
            hasFinish = true
            finish = day
        }
    }

    /// As the core takes it.
    var reading: BookReading {
        BookReading(
            id: name,
            start: hasStart ? Day.text(start) : "",
            finish: done && hasFinish ? Day.text(finish) : "",
            done: done
        )
    }

    static func == (a: Line, b: Line) -> Bool { a.reading == b.reading }
}

/// What is in the form, in a shape the form can hold.
private struct Draft: Equatable {
    var title = ""
    var authors: [Name] = []
    var publisher = ""
    var year = ""
    var pages = ""
    var isbn = ""
    /// The language it is written in, in the reader's own words.
    var language = ""
    /// As typed, with commas between.
    var genres = ""
    /// As typed, with commas between.
    var tags = ""
    var rating: Double?
    var notes = ""
    var readings: [Line] = []

    init() {}

    init(_ book: Book) {
        title = book.title
        authors = book.authors.map { Name(text: $0) }
        (publisher, year, isbn, language) = (book.publisher, book.year, book.isbn, book.language)
        pages = book.pages.map { String($0) } ?? ""
        genres = book.genres.joined(separator: ", ")
        tags = book.tags.joined(separator: ", ")
        (rating, notes) = (book.rating, book.notes)
        readings = book.readings.map { Line($0) }
    }

    /// A book Open Library found, still to be read.
    init(_ found: FoundBook) {
        title = found.title
        authors = found.authors.map { Name(text: $0) }
        (publisher, year, isbn, language) = (found.publisher, found.year, found.isbn, found.language)
        pages = found.pages.map { String($0) } ?? ""
        // The three genres most of what Open Library says of it name.
        genres = found.genres.joined(separator: ", ")
    }

    var genreList: [String] { parts(of: genres) }
    var tagList: [String] { parts(of: tags) }

    /// What was typed with commas between, one by one.
    private func parts(of typed: String) -> [String] {
        typed.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    /// What is the same here as in the form as it started, as the core
    /// names each field: what nobody touched.
    func untouched(since before: Draft) -> [String] {
        let same: [(String, Bool)] = [
            ("title", title == before.title),
            ("authors", authors.map(\.text) == before.authors.map(\.text)),
            ("publisher", publisher == before.publisher),
            ("year", year == before.year),
            ("pages", pages == before.pages),
            ("isbn", isbn == before.isbn),
            ("language", language == before.language),
            ("genres", genres == before.genres),
            ("tags", tags == before.tags),
            ("rating", rating == before.rating),
            ("notes", notes == before.notes),
        ]
        return same.filter(\.1).map(\.0)
    }

    /// As the core takes it. Without the readings, the book's stay as they
    /// are, and so do the fields named in `untouched`.
    func typed(withReadings: Bool, untouched: [String] = []) -> TypedBook {
        TypedBook(
            title: title,
            authors: authors.map(\.text),
            publisher: publisher,
            year: year,
            pages: UInt32(pages.trimmingCharacters(in: .whitespaces)),
            isbn: isbn,
            language: language,
            genres: genreList,
            tags: tagList,
            rating: rating,
            notes: notes,
            readings: withReadings ? readings.map(\.reading) : nil,
            untouched: untouched
        )
    }
}

/// What of a book is not the same in another, as the core names each field
/// and as a sentence does.
private func differences(_ a: Book, _ b: Book) -> [(field: String, name: String)] {
    let different: [(String, String, Bool)] = [
        ("title", "the title", a.title != b.title),
        ("authors", "the authors", a.authors != b.authors),
        ("publisher", "the publisher", a.publisher != b.publisher),
        ("year", "the year", a.year != b.year),
        ("pages", "the pages", a.pages != b.pages),
        ("isbn", "the ISBN", a.isbn != b.isbn),
        ("language", "the language", a.language != b.language),
        ("genres", "the genres", a.genres != b.genres),
        ("tags", "the tags", a.tags != b.tags),
        ("rating", "the rating", a.rating != b.rating),
        ("notes", "the notes", a.notes != b.notes),
    ]
    return different.filter(\.2).map { (field: $0.0, name: $0.1) }
}

/// The form a book is changed on, as a sheet of its own.
struct BookEditView: View {
    @ObservedObject var books: BooksModel
    let id: String

    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            BookForm(books: books, id: id, found: nil, cancel: "Cancel", leave: { dismiss() }, saved: { _ in dismiss() })
        }
    }
}

/// The form a book is filled in on: a new one, empty or as Open Library
/// knows it, or one being changed. It stands inside a NavigationStack.
struct BookForm: View {
    @ObservedObject var books: BooksModel
    /// The book being changed; nil for a new one.
    let id: String?
    /// What a new book starts from, when it was looked up.
    let found: FoundBook?
    /// What the way out without saving is called: "Cancel", or "Back".
    let cancel: String
    /// Leaves the form without saving.
    let leave: () -> Void
    /// Called with the book's id once it is stored.
    let saved: (String) -> Void

    @State private var draft = Draft()
    /// What the form started with, to tell whether anything was typed.
    @State private var before = Draft()
    /// The book as the form found it, to tell what another device changed since.
    @State private var opened: Book?
    /// What was last said to have been changed on another device too.
    @State private var warned = ""
    @State private var loaded = false
    /// What saving does to the cover, and the picture the form shows.
    @State private var cover = CoverChange.kept
    @State private var picture: UIImage?
    /// Whether the user chose or removed a cover here.
    @State private var coverTouched = false
    /// The cover of a looked-up book is on its way.
    @State private var fetching = false
    @State private var picked: PhotosPickerItem?
    @State private var problem = ""
    @State private var confirmingDiscard = false

    private var changed: Bool { draft != before || coverTouched }

    /// A new book can be saved as soon as it has a title; a book being
    /// changed, once something is different.
    private var canSave: Bool {
        id == nil ? !draft.title.trimmingCharacters(in: .whitespaces).isEmpty : changed
    }

    /// Where a new book stands, which is what its readings say: choosing a
    /// shelf writes the reading that puts it there.
    private var shelf: Binding<BookStatus> {
        Binding(
            get: {
                if draft.readings.contains(where: { !$0.done }) { return .reading }
                return draft.readings.isEmpty ? .want : .read
            },
            set: { status in
                switch status {
                case .want:
                    draft.readings = []
                case .reading:
                    if !draft.readings.contains(where: { !$0.done }) { draft.readings.append(Line(done: false)) }
                case .read:
                    if draft.readings.isEmpty { draft.readings.append(Line(done: true)) }
                    for at in draft.readings.indices { draft.readings[at].done = true }
                }
            }
        )
    }

    /// The tags other books carry that this one does not yet.
    private var offered: [String] {
        let has = draft.tagList.map { $0.lowercased() }
        return books.tags.map(\.tag).filter { !has.contains($0) }
    }

    /// The genres other books are of that this one is not yet.
    private var offeredGenres: [String] {
        let has = draft.genreList.map { $0.lowercased() }
        return books.genres.map(\.genre).filter { !has.contains($0.lowercased()) }
    }

    var body: some View {
        Form {
            coverSection
            Section {
                TextField("Title", text: $draft.title, axis: .vertical)
                    .textInputAutocapitalization(.sentences)
            }
            if id == nil {
                Section {
                    Picker("Shelf", selection: shelf) {
                        Text(shelfName(.want)).tag(BookStatus.want)
                        Text(shelfName(.reading)).tag(BookStatus.reading)
                        Text(shelfName(.read)).tag(BookStatus.read)
                    }
                    .pickerStyle(.segmented)
                }
            }
            authorsSection
            factsSection
            genresSection
            tagsSection
            Section("Rating") {
                StarPicker(rating: draft.rating, halves: books.halfStars) { stars in draft.rating = stars }
            }
            Section("Notes") {
                TextField("Notes", text: $draft.notes, axis: .vertical)
                    .lineLimit(3...)
                    .textInputAutocapitalization(.sentences)
            }
            readingsSection
            if !problem.isEmpty {
                Section { Text(problem).foregroundStyle(.red) }
            }
            if let id {
                Section {
                    Button("Delete book", role: .destructive) {
                        books.trash(id)
                        leave()
                    }
                }
            }
        }
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .navigationTitle(id == nil ? "New book" : "Edit book")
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
        .confirmationDialog("Discard what you typed?", isPresented: $confirmingDiscard, titleVisibility: .visible) {
            Button("Discard", role: .destructive) { leave() }
            Button("Keep editing", role: .cancel) {}
        }
        // A slip of the finger must not lose what was typed.
        .interactiveDismissDisabled(changed)
        .onChange(of: picked) { item in
            guard let item else { return }
            Task { await take(item) }
        }
        .onAppear(perform: load)
    }

    /// The cover, and the way to another one.
    private var coverSection: some View {
        Section {
            HStack(spacing: 16) {
                ZStack {
                    CoverView(image: picture, width: 60)
                    if fetching { ProgressView() }
                }
                PhotosPicker(selection: $picked, matching: .images) {
                    Label(picture == nil ? "Choose a cover" : "Choose another cover", systemImage: "photo")
                }
            }
            if picture != nil {
                Button("Remove the cover", role: .destructive) {
                    cover = id == nil ? .kept : .removed
                    picture = nil
                    coverTouched = true
                }
            }
        } footer: {
            Text("A cover is kept small, and encrypted like the rest.")
        }
    }

    /// Who wrote it, one name a line.
    private var authorsSection: some View {
        Section("Authors") {
            ForEach($draft.authors) { $name in
                TextField("Name", text: $name.text)
                    .textContentType(.name)
                    .textInputAutocapitalization(.words)
            }
            .onDelete { draft.authors.remove(atOffsets: $0) }
            Button { draft.authors.append(Name()) } label: { Label("Add an author", systemImage: "plus.circle.fill") }
        }
    }

    /// Who brought it out, when, how long it is, its number and its language.
    private var factsSection: some View {
        Section {
            Field(label: "Publisher", prompt: "", text: $draft.publisher)
                .textInputAutocapitalization(.words)
            Field(label: "Year", prompt: "1998", text: $draft.year)
                .keyboardType(.numberPad)
            Field(label: "Pages", prompt: "320", text: $draft.pages)
                .keyboardType(.numberPad)
            Field(label: "ISBN", prompt: "10 or 13 digits", text: $draft.isbn)
                .keyboardType(.numbersAndPunctuation)
            Field(label: "Language", prompt: "English", text: $draft.language)
                .textInputAutocapitalization(.words)
        }
    }

    /// Its genres, typed, and the ones other books are of to tap.
    private var genresSection: some View {
        Section {
            TextField("Genres", text: $draft.genres, prompt: Text("Genres, with commas between"))
                .textInputAutocapitalization(.sentences)
            if !offeredGenres.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(offeredGenres, id: \.self) { genre in
                            Button {
                                draft.genres = (draft.genreList + [genre]).joined(separator: ", ")
                            } label: {
                                TagChip(text: genre, systemImage: "plus")
                            }
                            .buttonStyle(.borderless)
                        }
                    }
                }
            }
        }
    }

    /// Its tags, typed, and the ones other books carry to tap.
    private var tagsSection: some View {
        Section {
            TextField("Tags", text: $draft.tags, prompt: Text("Tags, with commas between"))
            if !offered.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(offered, id: \.self) { tag in
                            Button {
                                draft.tags = (draft.tagList + [tag]).joined(separator: ", ")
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

    /// Every time it was read.
    private var readingsSection: some View {
        Section {
            ForEach($draft.readings) { $line in
                ReadingRow(line: $line)
            }
            .onDelete { draft.readings.remove(atOffsets: $0) }
            Button {
                // One reading is under way at most: a second one is of the past.
                draft.readings.append(Line(done: draft.readings.contains(where: { !$0.done })))
            } label: {
                Label("Add a reading", systemImage: "plus.circle.fill")
            }
        } header: {
            Text("Readings")
        } footer: {
            Text("One for every time you read it. A day you do not remember is left out.")
        }
    }

    private func load() {
        guard !loaded else { return }
        loaded = true
        if let id {
            guard let book = books.book(id) else { return }
            opened = book
            draft = Draft(book)
            picture = books.cover(of: book)
        } else if let found {
            draft = Draft(found)
            if !found.coverUrl.isEmpty {
                fetching = true
                Task { await fetch(found.coverUrl) }
            }
        }
        before = draft
    }

    /// Brings the cover Open Library has for the book that was looked up.
    private func fetch(_ address: String) async {
        let small = await books.fetchCover(address)
        fetching = false
        // Not over a picture chosen in the meantime.
        guard let small, !coverTouched else { return }
        cover = .picked(small)
        picture = UIImage(data: small)
    }

    /// Makes the picture that was chosen the cover the form shows and will save.
    private func take(_ item: PhotosPickerItem) async {
        let chosen = try? await item.loadTransferable(type: Data.self)
        picked = nil
        guard let chosen, let small = await smallCover(from: chosen) else {
            problem = "That picture could not be read."
            return
        }
        problem = ""
        cover = .picked(small)
        picture = UIImage(data: small)
        coverTouched = true
    }

    private func save() {
        let pages = draft.pages.trimmingCharacters(in: .whitespaces)
        if !pages.isEmpty && UInt32(pages) == nil {
            problem = "How many pages a book has is a number."
            return
        }
        // What nobody touched here stays as it is now, also when another
        // device has changed it since the form was opened.
        var untouched: [String] = []
        if let id, let opened {
            untouched = draft.untouched(since: before)
            // What was changed here and there is said once before it is written over.
            let both = (books.book(id).map { differences(opened, $0) } ?? [])
                .filter { !untouched.contains($0.field) }
                .map(\.name)
                .joined(separator: ", ")
            if !both.isEmpty && both != warned {
                warned = both
                problem = "Changed on another device while this form was open: \(both). Save again to keep what is here, or cancel to keep what is there."
                return
            }
        }
        do {
            // The same of the readings.
            let typed = draft.typed(
                withReadings: id == nil || draft.readings != before.readings, untouched: untouched
            )
            let stored = try books.save(id, typed, cover: cover)
            books.say(id == nil ? "Book added." : "Book saved.")
            saved(stored)
        } catch {
            // What the core will not store, such as a book with no title.
            problem = sentence(error)
        }
    }
}

/// One line of the form: what it is, and its value at the other end.
private struct Field: View {
    let label: String
    let prompt: String
    @Binding var text: String

    var body: some View {
        HStack {
            Text(label)
            TextField(prompt, text: $text)
                .multilineTextAlignment(.trailing)
        }
    }
}

/// One reading in the form: when it was started, whether it was finished,
/// and when.
private struct ReadingRow: View {
    @Binding var line: Line

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Start day known", isOn: $line.hasStart)
            if line.hasStart {
                DatePicker("Started", selection: $line.start, displayedComponents: .date)
            }
            Toggle("Finished", isOn: $line.done)
            if line.done {
                Toggle("Finish day known", isOn: $line.hasFinish)
                if line.hasFinish {
                    DatePicker("Finished", selection: $line.finish, displayedComponents: .date)
                }
            }
        }
        .padding(.vertical, 2)
    }
}
