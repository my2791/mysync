import Combine
import Foundation
import MysyncCore
import UIKit

/// A day as the core writes it, `2026-03-31`, where the user is. The core
/// has no clock and no time zone: the app says what today is.
enum Day {
    private static var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        return calendar
    }

    static func text(_ date: Date) -> String {
        let parts = calendar.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
    }

    static var today: String { text(Date()) }

    /// Noon of that day, so that no change of the clocks moves it to another.
    static func date(_ text: String) -> Date? {
        let parts = text.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3 else { return nil }
        return calendar.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2], hour: 12))
    }

    /// In words: "Today", "Yesterday", else "31 Mar", with the year when it
    /// is another.
    static func words(_ text: String) -> String {
        guard let date = date(text) else { return text }
        if calendar.isDateInToday(date) { return "Today" }
        if calendar.isDateInYesterday(date) { return "Yesterday" }
        let sameYear = calendar.component(.year, from: date) == calendar.component(.year, from: Date())
        let style = Date.FormatStyle().day().month(.abbreviated)
        return date.formatted(sameYear ? style : style.year())
    }

    /// With its year whichever it is, for a list of days long past: "31 Mar 2026".
    static func long(_ text: String) -> String {
        guard let date = date(text) else { return text }
        return date.formatted(Date.FormatStyle().day().month(.abbreviated).year())
    }

    /// In words, inside a sentence: "today", "yesterday", "on 31 Mar".
    static func when(_ text: String) -> String {
        let said = words(text)
        return ["Today", "Yesterday"].contains(said) ? said.lowercased() : "on \(said)"
    }
}

/// What was just done and can still be taken back, and what to say.
struct Undoable: Equatable {
    enum What: Equatable {
        /// A book started, finished or put back: the book as it was before.
        case readings(Book)
        /// A book put in the bin.
        case trashedBook(String)
        /// A quote put in the bin.
        case trashedQuote(String)
    }

    let what: What
    let text: String
}

/// What a form does to a book's cover.
enum CoverChange: Equatable {
    /// It stays as it is.
    case kept
    /// Another picture, already made small enough (`coverPicture`).
    case picked(Data)
    case removed
}

/// A saved search of the books. The core calls it a book view; here that
/// name is the screen of one book's.
typealias SavedBookView = MysyncCore.BookView

/// What is asked of Open Library goes out without cookies, and nothing of
/// it is kept on this device.
private let outside = URLSession(configuration: .ephemeral)

/// The books on this device: what the core knows about books, on top of the
/// replica and the sync the apps share (SyncedModel). The web app's
/// counterpart is app-web/src/books/books.js.
@MainActor
final class BooksModel: SyncedModel {
    override var app: SyncedApp { .books }

    /// How many books stand where, how many quotes there are and how much is in the bin.
    @Published private(set) var counts = BookCounts(want: 0, reading: 0, read: 0, quotes: 0, binned: 0)
    /// The tags the books carry, by name.
    @Published private(set) var tags: [BookTag] = []
    /// The genres the books are of, by name.
    @Published private(set) var genres: [BookGenre] = []
    /// The saved searches, by name, each with how many books it finds.
    @Published private(set) var views: [SavedBookView] = []
    /// The books in the bin, the most recently binned first.
    @Published private(set) var bin: [Book] = []
    /// The quotes that are in the bin on their own.
    @Published private(set) var quoteBin: [BookQuote] = []
    /// What was just done to a book or a quote, while it can be taken back.
    @Published private(set) var undoable: Undoable?
    private var forgetting: Task<Void, Never>?

    /// The covers shown so far, by the name the core gives each: a cover
    /// that changed has another name, so none of these is ever stale.
    private let covers = NSCache<NSString, UIImage>()

    func book(_ id: String) -> Book? {
        replica.book(id: id)
    }

    /// The books a listing asks for, in its order: those of a shelf, a
    /// tag or a genre, those some words or a search find. None when the
    /// search cannot be read.
    func list(_ listing: BookListing) -> [Book] {
        (try? replica.listBooks(listing: listing)) ?? []
    }

    func view(_ id: String) -> SavedBookView? {
        views.first { $0.id == id }
    }

    /// A genre as the list of genres writes it, however a book writes it:
    /// "Science Fiction" on one book is the "Science fiction" of the others.
    func genreNamed(_ name: String) -> String {
        replica.bookGenre(name: name) ?? name
    }

    /// The quotes kept out of a book, in the order they were written down.
    func quotes(of book: String) -> [BookQuote] {
        replica.quotesOf(book: book)
    }

    /// Every quote, the latest first; with `text`, those a search finds.
    func quotes(text: String = "") -> [BookQuote] {
        replica.quotes(text: text)
    }

    func quote(_ id: String) -> BookQuote? {
        replica.quote(id: id)
    }

    // ----------------------------------------------------------------- books

    /// Stores what was filled in: a new book without an id, otherwise that
    /// book changed, and its cover with it. Throws what the core refuses,
    /// in words; then nothing was stored.
    @discardableResult
    func save(_ id: String?, _ typed: TypedBook, cover: CoverChange = .kept) throws -> String {
        let saved = try replica.saveBook(id: id, typed: typed, now: now())
        switch cover {
        case .kept: stored()
        // The book is stored either way; a cover that is refused is said like any change that fails.
        case let .picked(picture): change { try replica.setBookCover(book: saved, picture: picture, now: now()) }
        case .removed: change { try replica.removeBookCover(book: saved, now: now()) }
        }
        return saved
    }

    /// Starts reading a book today; one that was read before is read once more.
    func start(_ book: Book) {
        change { try replica.startReading(id: book.id, today: Day.today, now: now()) }
        offerUndo(Undoable(what: .readings(book), text: book.timesRead > 0 ? "Reading it again." : "Reading it now."))
    }

    /// The book was read to the end today.
    func finish(_ book: Book) {
        change { try replica.finishReading(id: book.id, day: Day.today, now: now()) }
        offerUndo(Undoable(what: .readings(book), text: "Finished."))
    }

    /// The book was read some time ago, on a day nobody remembers; the form
    /// can still say which.
    func alreadyRead(_ book: Book) {
        change { try replica.finishReading(id: book.id, day: "", now: now()) }
        offerUndo(Undoable(what: .readings(book), text: "Read."))
    }

    /// Puts a book that is being read back where it was.
    func putBack(_ book: Book) {
        change { try replica.stopReading(id: book.id, now: now()) }
        offerUndo(Undoable(what: .readings(book), text: "Put back."))
    }

    /// Says which page a book has been read to; nil for no page. Throws
    /// what the core refuses, such as a page the book does not have.
    func setPage(_ id: String, _ page: UInt32?) throws {
        try replica.setBookPage(id: id, page: page, now: now())
        stored()
    }

    /// One to five stars; nil takes them away.
    func rate(_ id: String, _ stars: UInt8?) {
        change { try replica.rateBook(id: id, stars: stars, now: now()) }
    }

    /// Deleting: the book goes to the bin, its quotes and its cover with
    /// it, and stays there unless it is taken back.
    func trash(_ id: String) {
        change { try replica.trashBook(id: id, now: now()) }
        if bin.contains(where: { $0.id == id }) { offerUndo(Undoable(what: .trashedBook(id), text: "In the bin.")) }
    }

    func restore(_ id: String) {
        change { try replica.restoreBook(id: id, now: now()) }
    }

    /// The only thing that deletes for good.
    func emptyBin() {
        change { _ = try replica.emptyBookBin(now: now()) }
    }

    // ---------------------------------------------------------------- quotes

    /// Writes a quote down: a new one out of `book` without an id, else that
    /// one changed. Throws what the core refuses, in words.
    @discardableResult
    func saveQuote(_ id: String?, book: String, text: String, page: String) throws -> String {
        let saved = try replica.saveQuote(id: id, book: book, text: text, page: page, now: now())
        stored()
        return saved
    }

    func trashQuote(_ id: String) {
        change { try replica.trashQuote(id: id, now: now()) }
        if quoteBin.contains(where: { $0.id == id }) { offerUndo(Undoable(what: .trashedQuote(id), text: "In the bin.")) }
    }

    func restoreQuote(_ id: String) {
        change { try replica.restoreQuote(id: id, now: now()) }
    }

    // ----------------------------------------------------------------- views

    /// Keeps a search under a name, with the order its books are shown in:
    /// a new view without an id, which needs a name and a search. Of a view
    /// that is there, only what is given is written, and what is nil stays
    /// as it is now: a form says what was changed on it, so that what
    /// another device changed meanwhile is not put back. Throws what the
    /// core refuses, in words, such as a view with no name.
    @discardableResult
    func saveView(_ id: String?, name: String?, queryJson: String?, order: BookOrder?) throws -> String {
        let saved = try replica.saveBookView(
            id: id, name: name, queryJson: queryJson, sort: order?.sort, descending: order?.descending, now: now()
        )
        stored()
        return saved
    }

    /// Shows a view's books in another order. The order is the view's own:
    /// it goes to the other devices with it. Its name and its search stay
    /// as they are now.
    func reorder(_ view: SavedBookView, _ order: BookOrder) {
        change {
            _ = try replica.saveBookView(
                id: view.id, name: nil, queryJson: nil, sort: order.sort, descending: order.descending, now: now()
            )
        }
    }

    /// Deletes a view for good. Only the view: its books are not touched.
    func deleteView(_ id: String) {
        change { try replica.deleteBookView(id: id, now: now()) }
    }

    // ------------------------------------------------------------------ undo

    /// Shows what was done for a few seconds, with the way back.
    private func offerUndo(_ done: Undoable) {
        undoable = done
        forgetting?.cancel()
        forgetting = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 6_000_000_000)
            if !Task.isCancelled { self?.undoable = nil }
        }
    }

    /// Takes back what was last done.
    func undo() {
        guard let undoable else { return }
        forgetting?.cancel()
        self.undoable = nil
        switch undoable.what {
        case let .readings(before): change { try replica.restoreReadings(before: before, now: now()) }
        case let .trashedBook(id): change { try replica.restoreBook(id: id, now: now()) }
        case let .trashedQuote(id): change { try replica.restoreQuote(id: id, now: now()) }
        }
    }

    // ---------------------------------------------------------------- covers

    /// A book's cover, if it has one. Read and unpacked once, then kept
    /// for as long as there is room.
    func cover(of book: Book) -> UIImage? {
        if book.cover.isEmpty { return nil }
        let name = book.cover as NSString
        if let known = covers.object(forKey: name) { return known }
        guard let bytes = replica.bookCover(book: book.id), let image = UIImage(data: bytes) else { return nil }
        covers.setObject(image, forKey: name)
        return image
    }

    // ---------------------------------------------------------- Open Library

    /// Asks Open Library for what was typed, an ISBN or some words of a
    /// title, and gives back the books it found, each with its language
    /// where Open Library says it. What was typed is all that is sent. Throws, in words, when nothing was typed, an ISBN has a
    /// wrong digit or Open Library cannot be reached.
    func lookUp(_ typed: String) async throws -> [FoundBook] {
        try await Self.found(replica, typed)
    }

    private nonisolated static func found(_ replica: Replica, _ typed: String) async throws -> [FoundBook] {
        // One question for some words; two for an ISBN, the second for the
        // language of that edition. The answers go back in the same order.
        var answers: [Response] = []
        for request in try bookLookupRequests(typed: typed) {
            answers.append(await send(request, with: outside))
        }
        return try replica.readBookLookup(responses: answers)
    }

    /// Fetches the cover Open Library has for a book it found, made small
    /// enough to keep; nil when there is none or it cannot be had. Nothing
    /// is fetched from anywhere but Open Library's own covers.
    func fetchCover(_ address: String) async -> Data? {
        await Self.fetched(address)
    }

    private nonisolated static func fetched(_ address: String) async -> Data? {
        guard address.hasPrefix("https://covers.openlibrary.org/"), let url = URL(string: address) else { return nil }
        guard let (data, answer) = try? await outside.data(from: url),
              (answer as? HTTPURLResponse)?.statusCode == 200
        else { return nil }
        return await smallCover(from: data)
    }

    // ---------------------------------------------------------------- export

    /// Every book that is not in the bin, as JSON, each with its readings
    /// and its quotes. Covers are left out. Nothing in it is encrypted.
    func exportJson() -> Data {
        Data(replica.exportBooksJson().utf8)
    }

    /// How many books that copy holds.
    var exportCount: UInt32 {
        counts.want + counts.reading + counts.read
    }

    override func refresh() {
        super.refresh()
        counts = replica.bookCounts()
        tags = replica.bookTags()
        genres = replica.bookGenres()
        // A view whose search this version cannot read is not shown.
        views = replica.bookViews().filter { $0.queryJson != nil }
        bin = replica.bookBin()
        quoteBin = replica.quoteBin()
    }

    /// Only what touched a book or a quote is this app's to say.
    override func synced(_ outcome: SyncOutcome) {
        if !outcome.bookNotice.isEmpty { notice = outcome.bookNotice }
    }
}

/// Makes a picture a cover as the core keeps one: the longer side as long
/// as the core says at most, as a JPEG that weighs no more than the core
/// allows. Nil when the bytes are no picture. Work for a thread that is not
/// the screen's.
func coverPicture(from picture: Data) -> Data? {
    guard let image = UIImage(data: picture) else { return nil }
    let longer = max(image.size.width, image.size.height)
    guard longer > 0 else { return nil }
    let scale = min(1, CGFloat(bookCoverSide()) / longer)
    let size = CGSize(
        width: max(1, (image.size.width * scale).rounded()),
        height: max(1, (image.size.height * scale).rounded())
    )
    // One pixel a point, whatever the screen: the size is the core's, in pixels.
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    format.opaque = true
    let small = UIGraphicsImageRenderer(size: size, format: format).image { context in
        // A JPEG has nothing see-through: what was is white.
        UIColor.white.setFill()
        context.fill(CGRect(origin: .zero, size: size))
        image.draw(in: CGRect(origin: .zero, size: size))
    }
    let limit = Int(bookCoverLimit())
    let qualities: [CGFloat] = [0.8, 0.65, 0.5, 0.35, 0.2]
    for quality in qualities {
        if let data = small.jpegData(compressionQuality: quality), data.count <= limit { return data }
    }
    return nil
}

/// The same, away from the thread the screen is drawn on.
func smallCover(from picture: Data) async -> Data? {
    await Task.detached { coverPicture(from: picture) }.value
}

/// "1 book", "3 books".
func howManyBooks(_ count: some BinaryInteger) -> String {
    "\(count) book\(count == 1 ? "" : "s")"
}

/// "1 quote", "3 quotes".
func howManyQuotes(_ count: some BinaryInteger) -> String {
    "\(count) quote\(count == 1 ? "" : "s")"
}

/// What the core says, as a sentence.
func sentence(_ error: Error) -> String {
    let text = words(error)
    return text.hasSuffix(".") ? text : text.prefix(1).uppercased() + text.dropFirst() + "."
}

/// Where a book stands, as the shelves are called.
func shelfName(_ status: BookStatus) -> String {
    switch status {
    case .want: return "To read"
    case .reading: return "Reading"
    case .read: return "Read"
    }
}

/// Who wrote a book, in one line; empty when nobody is named.
func byline(_ authors: [String]) -> String {
    authors.joined(separator: ", ")
}

/// How far a book that is being read has been read: "Page 120 of 300",
/// "Page 120", or since when; nil when neither is known.
func progress(of book: Book) -> String? {
    guard book.status == .reading else { return nil }
    if let page = book.page {
        if let pages = book.pages, pages > 0 { return "Page \(page) of \(pages)" }
        return "Page \(page)"
    }
    if let started = book.started { return "Started \(Day.when(started))" }
    return nil
}
