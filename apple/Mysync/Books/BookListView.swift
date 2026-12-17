import MysyncCore
import SwiftUI
import UIKit

/// The books of one place: a shelf, a tag or all of them, with a search field on top.
struct BookListView: View {
    @ObservedObject var books: BooksModel
    let place: Place
    /// Opens the sheet a book is added on.
    let add: () -> Void

    @State private var typed = ""

    private var title: String {
        switch place {
        case let .shelf(status): return shelfName(status)
        case let .tag(tag): return "#\(tag)"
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

    /// What to say when there is nothing here, and what to do about it.
    private var nothing: (title: String, hint: String) {
        switch place {
        case .shelf(.reading): return ("Nothing is being read.", "Start a book from To read, or add one with +.")
        case .shelf(.want): return ("Nothing is waiting to be read.", "Add a book with +.")
        case .shelf(.read): return ("Nothing read yet.", "A book you finish comes here.")
        case .tag: return ("No book carries this tag.", "")
        default: return ("No books yet.", "Add one with +: look it up by its ISBN or its title, or type it in.")
        }
    }

    var body: some View {
        let sought = typed.trimmingCharacters(in: .whitespaces)
        let shown = books.books(shelf: shelf, tag: tag, text: sought)
        List {
            ForEach(shown, id: \.id) { book in
                NavigationLink(value: Place.book(book.id)) {
                    BookRow(book: book, cover: books.cover(of: book), showsShelf: shelf == nil)
                }
                .swipeActions {
                    Button(role: .destructive) {
                        books.trash(book.id)
                    } label: {
                        Label("Delete", systemImage: "trash")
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
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $typed, prompt: "Search")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button(action: add) { Label("Add a book", systemImage: "plus") }
            }
        }
        .safeAreaInset(edge: .bottom) { BooksStatus(books: books) }
        .animation(.default, value: books.said ?? books.status)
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

/// How a book was rated, to read: five stars, as many of them filled.
struct Stars: View {
    let rating: UInt8?

    var body: some View {
        HStack(spacing: 2) {
            ForEach(1...5, id: \.self) { star in
                Image(systemName: star <= Int(rating ?? 0) ? "star.fill" : "star")
            }
        }
        .foregroundStyle(Color.mysync)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(Int(rating ?? 0)) of 5 stars")
    }
}

/// The same to tap: a star gives the book that many, and the one it has
/// already takes them away.
struct StarPicker: View {
    let rating: UInt8?
    let rate: (UInt8?) -> Void

    var body: some View {
        HStack(spacing: 14) {
            ForEach(1...5, id: \.self) { star in
                Button {
                    rate(star == Int(rating ?? 0) ? nil : UInt8(star))
                } label: {
                    Image(systemName: star <= Int(rating ?? 0) ? "star.fill" : "star").font(.title2)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(star == 1 ? "1 star" : "\(star) stars")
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
