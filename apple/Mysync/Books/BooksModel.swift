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
        /// Several books put in the bin together.
        case trashedBooks([String])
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
    @Published private(set) var counts = BookCounts(want: 0, reading: 0, read: 0, quotes: 0, photos: 0, binned: 0)
    /// Whether a book can be given half a star: a setting of the account,
    /// the same on every device.
    @Published private(set) var halfStars = false
    /// How many photos are on their way to the server.
    @Published private(set) var sendingPhotos = 0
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
    /// The small pictures of the photos shown so far, by photo: a photo is never changed.
    private let thumbs = NSCache<NSString, UIImage>()
    /// The server is being asked to remove what it keeps of photos deleted for good.
    private var removing = false
    /// Not asked again before this: it failed, or the server cannot remove data yet.
    private var removeAfter = Date.distantPast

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

    /// Half a star to five stars (3.5); nil takes them away.
    func rate(_ id: String, _ stars: Double?) {
        change { try replica.rateBook(id: id, stars: stars, now: now()) }
    }

    /// Whether a book can be given half a star, on every device of the
    /// account. Turned off again, the halves that books have stay.
    func setHalfStars(_ on: Bool) {
        change { try replica.setHalfStars(on: on, now: now()) }
    }

    /// Deleting: the book goes to the bin, its quotes and its cover with
    /// it, and stays there unless it is taken back.
    func trash(_ id: String) {
        change { try replica.trashBook(id: id, now: now()) }
        if bin.contains(where: { $0.id == id }) { offerUndo(Undoable(what: .trashedBook(id), text: "In the bin.")) }
    }

    /// The same for several books at once, which are taken back together
    /// too. Only those that went are: a sync may have put one of them in the
    /// bin since the list was drawn, and that one is another device's doing.
    func trashAll(_ ids: [String]) {
        var moved: [String] = []
        change { moved = try replica.trashBooks(ids: ids, now: now()) }
        if !moved.isEmpty {
            offerUndo(Undoable(what: .trashedBooks(moved), text: "\(howManyBooks(moved.count)) in the bin."))
        }
    }

    func restore(_ id: String) {
        change { try replica.restoreBook(id: id, now: now()) }
    }

    /// The only thing that deletes a book for good: its quotes, its cover
    /// and its photos go with it.
    func emptyBin() {
        let photos = bin.flatMap { replica.photosOf(book: $0.id) }.compactMap { try? replica.bookPhotoManifest(id: $0.id) }
        change { _ = try replica.emptyBookBin(now: now()) }
        photos.forEach(PhotoChunks.forget)
    }

    // ---------------------------------------------------------------- photos

    /// The photos kept with a book, in the order they were added.
    func photos(of book: String) -> [BookPhoto] {
        replica.photosOf(book: book)
    }

    /// Every photo of a book that is not in the bin, the newest first.
    var photos: [BookPhoto] {
        replica.bookPhotos()
    }

    /// The small picture of a photo: it is on this device with the photo's
    /// entry, so a grid of them needs no server.
    func thumb(of photo: BookPhoto) -> UIImage? {
        let name = photo.id as NSString
        if let known = thumbs.object(forKey: name) { return known }
        guard let bytes = replica.bookPhotoThumb(id: photo.id), let image = UIImage(data: bytes) else { return nil }
        thumbs.setObject(image, forKey: name)
        return image
    }

    /// Keeps a picture with a book, as it was taken: sealed and sent to the
    /// server chunk by chunk, which needs the server. Throws, in words, a
    /// picture that cannot be read or is too large, a server that cannot be
    /// reached and what the core refuses.
    func addPhoto(to book: String, picture: Data) async throws {
        sendingPhotos += 1
        defer { sendingPhotos -= 1 }
        guard let ready = await Task.detached(operation: { photoToKeep(from: picture) }).value else {
            throw PhotoProblem(text: "That picture could not be read.")
        }
        guard UInt64(ready.bytes.count) <= bookPhotoLimit() else {
            throw PhotoProblem(text: "A photo takes \(bookPhotoLimit() / 1024 / 1024) MB at most.")
        }
        // Before anything is sent: a book that is gone keeps no photo.
        guard replica.book(id: book) != nil else { throw PhotoProblem(text: "The book is no longer there.") }
        // What is sent is written down first, and stored: chunks that end
        // up with no photo (the server is full, the connection drops, the
        // book went meanwhile, the app is closed) are on the server all
        // the same, and it is asked to remove them.
        let upload = try replica.beginUpload()
        var kept = false
        defer {
            replica.endUpload(upload: upload, kept: kept)
            if kept {
                stored()
            } else {
                // Asked at once where the server can be: what it kept of this counts toward the account's limit.
                storeQuietly()
                removeDeleted()
            }
        }
        let manifest = try await PhotoChunks(info: info).send(ready.bytes, mime: ready.mime) { [self] hash in
            try replica.uploadSends(upload: upload, chunk: hash)
            // Not sent unless that is stored: a chunk the server took and
            // this device has no record of could never be asked to be removed.
            do {
                try storeOrThrow()
            } catch {
                throw PhotoProblem(text: "Changes cannot be saved on this device (\(words(error))), so the photo was not sent.")
            }
        }
        _ = try replica.addBookPhoto(book: book, manifest: manifest, thumb: ready.thumb, now: now())
        kept = true
    }

    /// A photo itself: fetched from the server chunk by chunk and opened
    /// here. What was fetched is kept, sealed, so that the photo shows
    /// again without the server.
    func photo(_ id: String) async throws -> Data {
        let manifest = try replica.bookPhotoManifest(id: id)
        return try await PhotoChunks(info: info).fetch(manifest)
    }

    /// Deletes a photo, for good: it does not go through the bin. What the
    /// server keeps of it goes after the next sync.
    func deletePhoto(_ id: String) {
        let manifest = try? replica.bookPhotoManifest(id: id)
        change { try replica.deleteBookPhoto(id: id, now: now()) }
        thumbs.removeObject(forKey: id as NSString)
        if let manifest { PhotoChunks.forget(manifest) }
    }

    /// The server keeps a photo's sealed chunks until a device names them,
    /// which only a device can. It is asked once it has the deletion, after
    /// a sync that left nothing to fetch. The files app does the same for
    /// its files (`removeDeleted` in Files/FilesModel.swift).
    private func removeDeleted(full: Bool = false) {
        guard !removing, Date() >= removeAfter else { return }
        let ids = replica.fileRemovals()
        guard !ids.isEmpty else {
            storeQuietly()
            return
        }
        removing = true
        let (replica, session) = (replica, session)
        let waiting = ids.count
        Task {
            do {
                for id in ids {
                    let history = try await sendHistory(session, id: id)
                    var answers: [MysyncCore.Response] = []
                    for request in try session.fileRemovalRequests(replica: replica, id: id, history: history) {
                        let answer = await send(request)
                        answers.append(answer)
                        if !(200..<300).contains(answer.status) { break }
                    }
                    // A server from before it could remove data: left until the app is opened again.
                    if try !session.finishFileRemoval(replica: replica, id: id, responses: answers) {
                        removeAfter = .distantFuture
                        break
                    }
                }
            } catch {
                // Unreachable or failing: the photos stay listed for a later try.
                removeAfter = Date().addingTimeInterval(5 * 60)
            }
            removing = false
            storeQuietly()
            if replica.fileRemovals().count < waiting {
                // Room was made for the photo that was waiting to sync.
                if replica.unsent() > 0 { syncSoon(after: 0) }
            } else if full, Date() >= removeAfter {
                // Another device may have synced, so cleanup was refused (409).
                // Fetch without sending the photo. After the last page, synced
                // retries cleanup. A fetch alone never calls syncRefused.
                syncSoon(after: 0, fetching: true)
            }
        }
    }

    /// The account may be full of what an upload that stopped left on the
    /// server, and nothing here syncs until that is gone: so the server is
    /// asked to remove it now, and not only after a sync that worked. Only
    /// what uploads left behind is asked about while something is unsent
    /// (the core sees to that); the photos deleted for good wait as always.
    override func syncRefused() {
        // The server answers again: a try that found it unreachable is no reason to wait.
        if removeAfter != .distantFuture { removeAfter = .distantPast }
        removeDeleted(full: refusedWith == 507)
    }

    /// The photos this device fetched leave it with the books.
    override func signOut() {
        PhotoChunks.forgetAll()
        super.signOut()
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
        case let .trashedBooks(ids): change { _ = try replica.restoreBooks(ids: ids, now: now()) }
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

    // ---------------------------------------------------------------- covers for imported books

    private struct CoverBatch {
        let ids: [String]
        var checked = 0
        var saved = 0
        var failures = 0
        var consecutiveFailures = 0

        var progress: String {
            "\(checked) of \(ids.count) checked · \(saved) saved" + (failures > 0 ? " · \(failures) failed" : "")
        }
    }

    private var batch: CoverBatch?
    private var coverTask: Task<Void, Never>?
    private var nextSearch = Date.distantPast
    @Published private(set) var coverProgress = ""
    var findingCovers: Bool { batch != nil }
    var needsCovers: Bool { !replica.missingImportedCovers().isEmpty }

    func findCovers(for ids: [String]? = nil) {
        guard batch == nil else { return }
        let ids = ids ?? replica.missingImportedCovers()
        guard !ids.isEmpty else { return }
        batch = CoverBatch(ids: ids)
        coverProgress = batch?.progress ?? ""
        resumeCovers()
    }

    func stopFindingCovers() {
        guard let batch else { return }
        coverTask?.cancel()
        coverTask = nil
        self.batch = nil
        coverProgress = batch.progress + ". Stopped."
    }

    // Keep our place across a trip to the background, but never run a search
    // while another account could be taking over the session.
    override func stop() {
        coverTask?.cancel()
        coverTask = nil
        super.stop()
    }

    override func start() {
        super.start()
        resumeCovers()
    }

    private func resumeCovers() {
        guard batch != nil, coverTask == nil else { return }
        coverTask = Task {
            while var current = batch, !Task.isCancelled {
                var reason = ""
                do {
                    if try await findCover(current.ids[current.checked]) { current.saved += 1 }
                    current.consecutiveFailures = 0
                } catch {
                    current.failures += 1
                    current.consecutiveFailures += 1
                    if error is RateLimited || current.consecutiveFailures >= 3 {
                        reason = ". Open Library is unavailable. Try again later."
                    }
                }
                guard !Task.isCancelled else { return }
                current.checked += 1
                let finished = current.checked == current.ids.count || !reason.isEmpty
                batch = finished ? nil : current
                coverProgress = current.progress + reason
            }
            if !Task.isCancelled { coverTask = nil }
        }
    }

    private struct RateLimited: Error {}

    private static func libraryData(_ address: String) async throws -> Data {
        guard let url = URL(string: address) else { throw URLError(.badURL) }
        var request = URLRequest(url: url, timeoutInterval: 15)
        request.httpShouldHandleCookies = false
        let (data, response) = try await outside.data(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode
        if status == 429 { throw RateLimited() }
        if status == 404 { return Data() }
        guard status == 200 else { throw URLError(.badServerResponse) }
        return data
    }

    private func findCover(_ id: String) async throws -> Bool {
        for byTitle in [false, true] {
            guard replica.importedCoverQuery(id: id, byTitle: byTitle) != nil else { continue }
            // At most one search per second, including fallbacks and retries.
            let delay = nextSearch.timeIntervalSinceNow
            if delay > 0 { try await Task.sleep(nanoseconds: UInt64(delay * 1e9)) }
            try Task.checkCancellation()
            guard let query = replica.importedCoverQuery(id: id, byTitle: byTitle) else { continue }
            nextSearch = Date().addingTimeInterval(1.1)
            let data = try await Self.libraryData(query)
            try Task.checkCancellation()
            guard let body = String(data: data, encoding: .utf8),
                  let address = try replica.importedCoverUrl(id: id, query: query, body: body),
                  address.hasPrefix("https://covers.openlibrary.org/")
            else { continue }
            let image = try await Self.libraryData(address)
            guard !image.isEmpty else { continue }
            guard let picture = await smallCover(from: image) else { throw URLError(.cannotDecodeContentData) }
            try Task.checkCancellation()
            if try replica.saveImportedCover(id: id, query: query, picture: picture, now: now()) {
                stored()
                return true
            }
        }
        return false
    }

    // ---------------------------------------------------------------- import and export

    func importSummary(_ file: BookFile) -> ImportSummary {
        replica.bookImportSummary(file: file)
    }

    func importBooks(_ file: BookFile, withCovers: Bool) throws -> Int {
        let ids = try replica.importBookIds(file: file, now: now())
        if !ids.isEmpty { stored() }
        if withCovers { findCovers(for: ids) }
        return ids.count
    }

    /// Every book that is not in the bin, as JSON, each with its readings
    /// and its quotes. Covers and photos are left out. Nothing in it is encrypted.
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
        halfStars = replica.settings().halfStars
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
        guard !outcome.more else { return }
        // A cover or a photo that was added here to a book another device
        // deleted for good meanwhile shows nowhere: it goes, now that this
        // device has seen the deletion.
        if let dropped = try? replica.dropLostBookParts(now: now()), dropped > 0 {
            thumbs.removeAllObjects()
            stored()
        }
        // The server has the deletions now: it can let go of the photos that went with them.
        removeDeleted()
    }
}

/// Makes a picture a cover as the core keeps one: the longer side as long
/// as the core says at most, as a JPEG that weighs no more than the core
/// allows. Nil when the bytes are no picture. Work for a thread that is not
/// the screen's.
func coverPicture(from picture: Data) -> Data? {
    smallPicture(from: picture, side: bookCoverSide(), limit: bookCoverLimit())
}

/// A picture made small: its longer side `side` pixels at most, as a JPEG
/// of `limit` bytes at most. Nil when the bytes are no picture, or one
/// that cannot be made that light.
func smallPicture(from picture: Data, side: UInt32, limit: UInt32) -> Data? {
    guard let image = UIImage(data: picture) else { return nil }
    let longer = max(image.size.width, image.size.height)
    guard longer > 0 else { return nil }
    let scale = min(1, CGFloat(side) / longer)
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
    let limit = Int(limit)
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

/// "1 photo", "3 photos".
func howManyPhotos(_ count: some BinaryInteger) -> String {
    "\(count) photo\(count == 1 ? "" : "s")"
}

/// A rating as a number is said: "4", "3.5".
func starsText(_ rating: Double) -> String {
    rating == rating.rounded() ? String(Int(rating)) : String(rating)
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
