import MysyncCore
import SwiftUI

/// Every quote, the latest first, with a search field on top. A quote leads
/// to its book; swiped, it is changed or deleted.
struct QuotesView: View {
    @ObservedObject var books: BooksModel

    @State private var typed = ""
    @State private var quoting: Quoting?

    var body: some View {
        let sought = typed.trimmingCharacters(in: .whitespaces)
        let shown = books.quotes(text: sought)
        List {
            ForEach(shown, id: \.id) { quote in
                row(quote)
                    .swipeActions {
                        Button(role: .destructive) {
                            books.trashQuote(quote.id)
                        } label: {
                            Label("Delete", systemImage: "trash")
                        }
                        Button {
                            quoting = Quoting(book: quote.book, quote: quote.id)
                        } label: {
                            Label("Edit", systemImage: "pencil")
                        }
                        .tint(.mysync)
                    }
            }
        }
        .listStyle(.plain)
        .overlay {
            if !shown.isEmpty {
                EmptyView()
            } else if !sought.isEmpty {
                EmptyState(systemImage: "magnifyingglass", title: "No quote matches.")
            } else if books.fetching {
                ProgressView("Fetching your books…")
            } else {
                EmptyState(systemImage: "text.quote", title: "No quotes yet.", hint: "Write one down on its book’s screen.")
            }
        }
        .navigationTitle("Quotes")
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $typed, prompt: "Search")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .safeAreaInset(edge: .bottom) { BooksStatus(books: books) }
        .animation(.default, value: books.said ?? books.status)
        .sheet(item: $quoting) { quoting in
            QuoteEditView(books: books, book: quoting.book, id: quoting.quote)
        }
    }

    /// A quote whose book is still there leads to it; one whose book is
    /// gone for good can only be changed.
    @ViewBuilder
    private func row(_ quote: BookQuote) -> some View {
        if books.book(quote.book) != nil {
            NavigationLink(value: Place.book(quote.book)) {
                QuoteText(quote: quote, source: true)
            }
        } else {
            Button {
                quoting = Quoting(book: quote.book, quote: quote.id)
            } label: {
                QuoteText(quote: quote, source: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }
}
