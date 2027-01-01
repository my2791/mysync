import MysyncCore
import SwiftUI
import UIKit

/// The books of one place: a shelf, a tag, a genre, a saved search or all
/// of them, in the order chosen for it, with a search field on top.
struct BookListView: View {
    @ObservedObject var books: BooksModel
    let place: Place
    /// Opens another place on top of this one: the form a view is changed on.
    let show: (Place) -> Void
    /// Opens the sheet a book is added on.
    let add: () -> Void

    @State private var typed = ""
    /// The order chosen here for anything but a view: this device remembers
    /// it for each kind of list.
    @State private var chosen: BookOrder
    /// Choosing several books: whether that is going on, and which are chosen.
    @State private var selecting = false
    @State private var picked = Set<String>()

    init(books: BooksModel, place: Place, show: @escaping (Place) -> Void, add: @escaping () -> Void) {
        self.books = books
        self.place = place
        self.show = show
        self.add = add
        _chosen = State(initialValue: place.orderKey.map { BookOrder.remembered(for: $0) } ?? BookOrder())
    }

    /// The saved search this shows, when it shows one that is still there.
    private var view: SavedBookView? {
        if case let .view(id) = place { return books.view(id) }
        return nil
    }

    private var title: String {
        switch place {
        case let .shelf(status): return shelfName(status)
        case let .tag(tag): return "#\(tag)"
        case let .genre(genre): return genre
        case .view: return view?.name ?? "View"
        default: return "All books"
        }
    }

    /// The shelf this shows, when it shows one: its rows need not say where they stand.
    private var shelf: BookStatus? {
        if case let .shelf(status) = place { return status }
        return nil
    }

    private var tag: String {
        if case let .tag(tag) = place { return tag }
        return ""
    }

    private var genre: String {
        if case let .genre(genre) = place { return genre }
        return ""
    }

    /// The order the books are shown in. A view's is its own, kept with it
    /// on every device; any other list's is this device's to remember.
    private var order: Binding<BookOrder> {
        Binding(
            get: { view.map { BookOrder(sort: $0.sort, descending: $0.descending) } ?? chosen },
            set: { order in
                if let view {
                    books.reorder(view, order)
                } else {
                    chosen = order
                    if let key = place.orderKey { order.remember(for: key) }
                }
            }
        )
    }

    /// What to say when there is nothing here, and what to do about it.
    private var nothing: (title: String, hint: String) {
        switch place {
        case .shelf(.reading): return ("Nothing is being read.", "Start a book from To read, or add one with +.")
        case .shelf(.want): return ("Nothing is waiting to be read.", "Add a book with +.")
        case .shelf(.read): return ("Nothing read yet.", "A book you finish comes here.")
        case .tag: return ("No book carries this tag.", "")
        case .genre: return ("No book is of this genre.", "")
        case .view: return view == nil ? ("This view was deleted.", "") : ("No book matches this view.", "Edit changes what it looks for.")
        default: return ("No books yet.", "Add one with +: look it up by its ISBN or its title, or type it in.")
        }
    }

    /// The books to show. A view that is gone shows none.
    private func shown(_ sought: String) -> [Book] {
        if case .view = place, view == nil { return [] }
        let order = order.wrappedValue
        return books.list(BookListing(
            shelf: shelf, tag: tag, genre: genre, text: sought, queryJson: view?.queryJson,
            sort: order.sort, descending: order.descending
        ))
    }

    var body: some View {
        let sought = typed.trimmingCharacters(in: .whitespaces)
        let shown = shown(sought)
        List {
            if let view, !view.description.isEmpty {
                // What the view looks for, in words.
                Text(view.description)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .listRowSeparator(.hidden)
            }
            ForEach(shown, id: \.id) { book in
                if selecting {
                    choice(of: book)
                } else {
                    NavigationLink(value: Place.book(book.id)) { row(book) }
                        .swipeActions {
                            Button(role: .destructive) {
                                books.trash(book.id)
                            } label: {
                                Label("Delete", systemImage: "trash")
                            }
                        }
                }
            }
        }
        .listStyle(.plain)
        .overlay {
            if !shown.isEmpty {
                EmptyView()
            } else if !sought.isEmpty {
                EmptyState(systemImage: "magnifyingglass", title: "No book matches.")
            } else if books.fetching {
                // Not "no books" while they are still on their way here.
                ProgressView("Fetching your books…")
            } else {
                EmptyState(systemImage: "books.vertical", title: nothing.title, hint: nothing.hint)
            }
        }
        .onChange(of: shown.map(\.id)) { ids in
            // Only what is listed can be chosen: nothing is deleted that is not seen here.
            picked.formIntersection(ids)
            if ids.isEmpty { selecting = false }
        }
        .navigationTitle(selecting ? "\(picked.count) selected" : title)
        .navigationBarTitleDisplayMode(.inline)
        // While books are being chosen, Done stands where the way back is.
        .navigationBarBackButtonHidden(selecting)
        .searchable(text: $typed, prompt: "Search")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .toolbar {
            if selecting {
                ToolbarItem(placement: .navigationBarLeading) {
                    Button("Done") { stopSelecting() }
                }
                ToolbarItem(placement: .primaryAction) {
                    let all = picked.count == shown.count
                    Button(all ? "None" : "All") { picked = all ? [] : Set(shown.map(\.id)) }
                        .accessibilityLabel(all ? "Select none" : "Select all")
                }
            } else {
                ToolbarItemGroup(placement: .primaryAction) {
                    if let view {
                        // The form the view's search is changed on, on top of its books.
                        Button("Edit") { show(.search(view.id)) }
                    }
                    Button { withAnimation { selecting = true } } label: {
                        Label("Select books", systemImage: "checkmark.circle")
                    }
                    .disabled(shown.isEmpty)
                    BookSortMenu(order: order)
                    Button(action: add) { Label("Add a book", systemImage: "plus") }
                }
            }
        }
        .safeAreaInset(edge: .bottom) {
            if selecting { selectBar } else { BooksStatus(books: books) }
        }
        .animation(.default, value: books.said ?? books.status)
    }

    private func row(_ book: Book) -> some View {
        BookRow(book: book, cover: books.cover(of: book), showsShelf: shelf == nil)
    }

    /// A book while several are being chosen: a tap ticks it, or unticks it.
    private func choice(of book: Book) -> some View {
        let chosen = picked.contains(book.id)
        return Button {
            if chosen { picked.remove(book.id) } else { picked.insert(book.id) }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: chosen ? "checkmark.circle.fill" : "circle")
                    .font(.title3)
                    .foregroundStyle(chosen ? Color.mysync : Color.secondary)
                    .accessibilityHidden(true)
                row(book)
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowBackground(chosen ? Color.mysync.opacity(0.14) : nil)
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }

    private func stopSelecting() {
        withAnimation {
            selecting = false
            picked = []
        }
    }

    /// What can be done with the chosen books.
    private var selectBar: some View {
        Button(role: .destructive) {
            let ids = Array(picked)
            stopSelecting()
            books.trashAll(ids)
        } label: {
            Label(picked.isEmpty ? "Delete" : "Delete \(howManyBooks(picked.count))", systemImage: "trash")
        }
        .font(.subheadline.weight(.medium))
        .disabled(picked.isEmpty)
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
        .background(.regularMaterial, in: Capsule())
        .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
        .padding(.bottom, 8)
    }
}

/// A book in a list: its cover, what it is called, who wrote it and where it stands.
struct BookRow: View {
    let book: Book
    let cover: UIImage?
    /// Whether to say which shelf it is on: where the list shows more than one.
    var showsShelf = false

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            CoverView(image: cover, width: 40)
            VStack(alignment: .leading, spacing: 3) {
                Text(book.title).font(.headline).lineLimit(2)
                if !book.authors.isEmpty {
                    Text(byline(book.authors)).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                }
                if !under.isEmpty {
                    Text(under).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                }
                if book.rating != nil {
                    Stars(rating: book.rating).font(.caption)
                }
                if book.quotes + book.photos > 0 {
                    HStack(spacing: 10) {
                        if book.quotes > 0 {
                            Label("\(book.quotes)", systemImage: "text.quote").accessibilityLabel(howManyQuotes(book.quotes))
                        }
                        if book.photos > 0 {
                            Label("\(book.photos)", systemImage: "photo").accessibilityLabel(howManyPhotos(book.photos))
                        }
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                if book.conflictOf != nil {
                    Label("Conflict copy", systemImage: "arrow.triangle.branch")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.orange)
                }
            }
        }
        .padding(.vertical, 2)
    }

    /// Where it stands and how far it has been read, in one line.
    private var under: String {
        var parts: [String] = []
        if showsShelf { parts.append(shelfName(book.status)) }
        if let far = progress(of: book) { parts.append(far) }
        if book.status == .read, let finished = book.finished { parts.append("Finished \(Day.when(finished))") }
        return parts.joined(separator: " · ")
    }
}

/// A book's cover at a width, or a plain book where it has none.
struct CoverView: View {
    let image: UIImage?
    let width: CGFloat

    var body: some View {
        ZStack {
            Color.mysync.opacity(0.12)
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFill()
                    .frame(width: width, height: width * 1.5)
            } else {
                Image(systemName: "book.closed")
                    .font(.system(size: width * 0.4))
                    .foregroundStyle(Color.mysync.opacity(0.7))
            }
        }
        .frame(width: width, height: width * 1.5)
        .clipShape(RoundedRectangle(cornerRadius: max(3, width / 16)))
        .accessibilityHidden(true)
    }
}

/// The star to draw at a place for a rating: full, half or empty.
func starImage(_ star: Int, of rating: Double) -> String {
    if rating >= Double(star) { return "star.fill" }
    return rating >= Double(star) - 0.5 ? "star.leadinghalf.filled" : "star"
}

/// How a book was rated, to read: five stars, as many of them filled, and
/// half a one where the rating has a half.
struct Stars: View {
    let rating: Double?

    var body: some View {
        HStack(spacing: 2) {
            ForEach(1...5, id: \.self) { star in
                Image(systemName: starImage(star, of: rating ?? 0))
            }
        }
        .foregroundStyle(Color.mysync)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(starsText(rating ?? 0)) of 5 stars")
    }
}

/// The same to tap: a star gives the book that many, and the one it has
/// already takes them away. Where half stars are given (`halves`, the
/// account's setting), the star it has already makes it half a star less,
/// and once more makes it whole again. A half the book has is shown either way.
struct StarPicker: View {
    let rating: Double?
    var halves = false
    let rate: (Double?) -> Void

    /// What tapping a star makes of the rating.
    private func tapped(_ star: Int) -> Double? {
        let whole = Double(star)
        guard halves else { return rating == whole ? nil : whole }
        return rating == whole ? whole - 0.5 : whole
    }

    var body: some View {
        HStack(spacing: 14) {
            ForEach(1...5, id: \.self) { star in
                Button {
                    rate(tapped(star))
                } label: {
                    Image(systemName: starImage(star, of: rating ?? 0)).font(.title2)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(star == 1 ? "1 star" : "\(star) stars")
                .accessibilityHint(halves ? "Again for half a star less" : "")
            }
            Spacer()
            if rating != nil {
                Button("Clear") { rate(nil) }
                    .buttonStyle(.borderless)
                    .font(.footnote)
            }
        }
        .foregroundStyle(Color.mysync)
    }
}
