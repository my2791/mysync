import MysyncCore
import SwiftUI

/// What a screen shows: the books of a shelf, all of them, those that carry
/// a tag, the quotes, or one book.
enum Place: Hashable {
    case shelf(BookStatus)
    case all
    case tag(String)
    case quotes
    case book(String)
}

/// The way in: the shelves, the quotes and the tags.
struct BookHomeView: View {
    @ObservedObject var books: BooksModel
    let signOut: () -> Void

    /// The app opens on what is being read. The first is the shelf, the
    /// tag or the quotes; what follows is the book opened from there.
    @State private var path: [Place] = [.shelf(.reading)]
    @State private var adding = false
    @State private var showBin = false
    @State private var showSettings = false
    @Environment(\.horizontalSizeClass) private var width

    /// On a wide screen the places and the books of the open one are side by side.
    private var sideBySide: Bool { width == .regular }

    /// What is open on top of the first place: beside the places, that is
    /// all the right-hand side has to push.
    private var onTop: Binding<[Place]> {
        Binding(get: { Array(path.dropFirst()) }, set: { path = Array(path.prefix(1)) + $0 })
    }

    var body: some View {
        Group {
            if sideBySide {
                NavigationSplitView {
                    places.navigationSplitViewColumnWidth(min: 260, ideal: 320, max: 400)
                } detail: {
                    NavigationStack(path: onTop) {
                        Group {
                            if let place = path.first {
                                screen(place).id(place)
                            } else {
                                EmptyState(systemImage: "books.vertical", title: "No shelf open.", hint: "Choose a shelf, a tag or the quotes.")
                            }
                        }
                        .navigationDestination(for: Place.self) { place in screen(place) }
                    }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $path) {
                    places.navigationDestination(for: Place.self) { place in screen(place) }
                }
            }
        }
        .sheet(isPresented: $adding) {
            BookAddView(books: books) { id in open(id) }
        }
        .sheet(isPresented: $showBin) { BookBinView(books: books) }
        .sheet(isPresented: $showSettings) { BookSettingsView(books: books, signOut: signOut) }
        .alert("Sync", isPresented: Binding(get: { books.notice != nil }, set: { if !$0 { books.notice = nil } })) {
            Button("OK") {}
        } message: {
            Text(books.notice ?? "")
        }
    }

    /// What one place looks like.
    @ViewBuilder
    private func screen(_ place: Place) -> some View {
        switch place {
        case let .book(id):
            BookView(books: books, id: id) { close(id) }
        case .quotes:
            QuotesView(books: books)
        default:
            BookListView(books: books, place: place) { adding = true }
        }
    }

    /// Shows a book on top of the place that is open: the one just added.
    private func open(_ id: String) {
        path = Array(path.prefix(1)) + [.book(id)]
    }

    /// Takes a book off the screen: it was deleted, here or elsewhere.
    private func close(_ id: String) {
        path.removeAll { $0 == .book(id) }
    }

    /// The way to one place: a link that pushes it, or beside its books a row that shows it is the open one.
    @ViewBuilder
    private func way(to place: Place, systemImage: String, name: String, count: UInt32) -> some View {
        if sideBySide {
            Button { path = [place] } label: {
                PlaceRow(systemImage: systemImage, name: name, count: count).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .listRowBackground(path.first == place ? Color.mysync.opacity(0.14) : nil)
        } else {
            NavigationLink(value: place) { PlaceRow(systemImage: systemImage, name: name, count: count) }
        }
    }

    /// The shelves, the quotes and the tags.
    private var places: some View {
        List {
                Section {
                    way(to: .shelf(.reading), systemImage: "book", name: shelfName(.reading), count: books.counts.reading)
                    way(to: .shelf(.want), systemImage: "bookmark", name: shelfName(.want), count: books.counts.want)
                    way(to: .shelf(.read), systemImage: "checkmark.circle", name: shelfName(.read), count: books.counts.read)
                    way(to: .all, systemImage: "books.vertical", name: "All books", count: books.exportCount)
                }
                Section {
                    way(to: .quotes, systemImage: "text.quote", name: "Quotes", count: books.counts.quotes)
                }
                if !books.tags.isEmpty {
                    Section("Tags") {
                        ForEach(books.tags, id: \.tag) { tag in
                            way(to: .tag(tag.tag), systemImage: "tag", name: tag.tag, count: tag.count)
                        }
                    }
                }
                // As on the web: the bin shows when something is in it.
                if books.counts.binned > 0 {
                    Section {
                        Button { showBin = true } label: {
                            PlaceRow(systemImage: "trash", name: "Bin", count: books.counts.binned).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .navigationTitle("Books")
            .toolbar {
                ToolbarItem(placement: .navigationBarLeading) {
                    Menu {
                        Button { showSettings = true } label: { Label("Settings", systemImage: "gearshape") }
                        Button { showBin = true } label: { Label("Bin", systemImage: "trash") }
                    } label: {
                        Label("More", systemImage: "ellipsis.circle")
                    }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button { adding = true } label: { Label("Add a book", systemImage: "plus") }
                }
            }
            .safeAreaInset(edge: .bottom) {
                // Beside an open place, that place's screen already says how the sync stands.
                if !sideBySide || path.isEmpty { BooksStatus(books: books) }
            }
            .animation(.default, value: books.said ?? books.status)
    }
}

/// A way in, and how many books or quotes are behind it.
struct PlaceRow: View {
    let systemImage: String
    let name: String
    let count: UInt32

    var body: some View {
        HStack {
            Label(name, systemImage: systemImage)
            Spacer()
            if count > 0 {
                Text("\(count)").foregroundStyle(.secondary).monospacedDigit()
            }
        }
    }
}

/// The sync in a few words, what was just done, or what was done to a book
/// and can still be taken back.
struct BooksStatus: View {
    @ObservedObject var books: BooksModel

    var body: some View {
        Group {
            if let done = books.undoable {
                HStack(spacing: 14) {
                    Label(done.text, systemImage: "checkmark.circle")
                    Button("Undo") { books.undo() }.fontWeight(.semibold)
                }
                .modifier(Capsuled())
            } else if let status = books.said ?? books.status {
                Label(status, systemImage: books.said == nil ? icon : "checkmark.circle")
                    .foregroundStyle(.secondary)
                    .modifier(Capsuled())
            }
        }
        .animation(.default, value: books.undoable)
    }

    private var icon: String {
        switch books.connection {
        case .ok: return "arrow.triangle.2.circlepath"
        case .offline: return "wifi.slash"
        case .problem: return "exclamationmark.triangle"
        }
    }
}

private struct Capsuled: ViewModifier {
    func body(content: Content) -> some View {
        content
            .font(.footnote.weight(.medium))
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(.regularMaterial, in: Capsule())
            .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
            .padding(.bottom, 8)
            .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}
