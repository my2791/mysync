import Combine
import Foundation
import MysyncCore
import UIKit

/// What was just done and can still be taken back, and what to say.
struct Undoable: Equatable {
    enum What: Equatable {
        /// A recipe put in the bin.
        case trashed(String)
    }

    let what: What
    let text: String
}

/// A saved search of the recipes. The core calls it a recipe view; here
/// that name is the screen of one recipe's.
typealias SavedRecipeView = MysyncCore.RecipeView

/// How long the model is given: reading a page of handwriting, or
/// fetching a web page first, can take minutes.
private let patience: TimeInterval = 5 * 60
/// How long a provider is given to say which models it has.
private let listPatience: TimeInterval = 30

/// What is asked of the provider goes out without cookies, and nothing of it is
/// kept on this device.
private let outside: URLSession = {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.timeoutIntervalForRequest = patience
    configuration.timeoutIntervalForResource = patience
    return URLSession(configuration: configuration)
}()

/// The recipes on this device: what the core knows about recipes, on top
/// of the replica and the sync the apps share (SyncedModel). The web app's
/// counterpart is app-web/src/recipes/recipes.js.
@MainActor
final class RecipesModel: SyncedModel {
    override var app: SyncedApp { .recipes }

    /// How many recipes and photos there are, and how much is in the bin.
    @Published private(set) var counts = RecipeCounts(recipes: 0, photos: 0, binned: 0)
    /// What recipes are read with and into: settings of the account, the
    /// same on every device. The key itself never leaves the core.
    @Published private(set) var settings = RecipeSettings(language: "English", model: "", modelAvailable: true, hasKey: false, keyEnding: "")
    var usesOpenAI: Bool { settings.model.hasPrefix("gpt-") }
    /// The models recipes can be read by, grouped by provider: those each
    /// provider last said it has.
    @Published private(set) var models: [RecipeModel] = []
    /// How many photos are on their way to the server.
    @Published private(set) var sendingPhotos = 0
    /// Why the photos a recipe was read from were not kept with it, to say
    /// on whatever screen is open by then.
    @Published var problem: String?
    /// The tags the recipes carry, by name.
    @Published private(set) var tags: [RecipeTag] = []
    /// The saved searches, by name, each with how many recipes it finds.
    @Published private(set) var views: [SavedRecipeView] = []
    /// The recipes in the bin, the most recently binned first.
    @Published private(set) var bin: [Recipe] = []
    /// What was just done to a recipe, while it can be taken back.
    @Published private(set) var undoable: Undoable?
    private var forgetting: Task<Void, Never>?

    /// The small pictures of the photos shown so far, by photo: a photo is never changed.
    private let thumbs = NSCache<NSString, UIImage>()
    /// The server is being asked to remove what it keeps of photos deleted for good.
    private var removing = false
    /// Not asked again before this: it failed, or the server cannot remove data yet.
    private var removeAfter = Date.distantPast

    func recipe(_ id: String) -> Recipe? {
        replica.recipe(id: id)
    }

    /// The recipes a listing asks for, in its order: all of them, those of
    /// a tag, those some words or a search find. None when the search
    /// cannot be read.
    func list(_ listing: RecipeListing) -> [Recipe] {
        (try? replica.listRecipes(listing: listing)) ?? []
    }

    func view(_ id: String) -> SavedRecipeView? {
        views.first { $0.id == id }
    }

    // --------------------------------------------------------------- recipes

    /// Stores what was filled in: a new recipe without an id, otherwise
    /// that recipe changed. Throws what the core refuses, in words; then
    /// nothing was stored.
    @discardableResult
    func save(_ id: String?, _ typed: TypedRecipe) throws -> String {
        let saved = try replica.saveRecipe(id: id, typed: typed, now: now())
        stored()
        return saved
    }

    /// The ingredients of a recipe for so many servings, the amounts worked
    /// out by the core; as they are written where that cannot be done.
    func ingredients(of recipe: Recipe, for servings: UInt32) -> [RecipeIngredient] {
        (try? replica.recipeIngredients(id: recipe.id, servings: servings)) ?? recipe.ingredients
    }

    /// Deleting: the recipe goes to the bin, its photos with it, and stays
    /// there unless it is taken back.
    func trash(_ id: String) {
        change { try replica.trashRecipe(id: id, now: now()) }
        if bin.contains(where: { $0.id == id }) { offerUndo(Undoable(what: .trashed(id), text: "In the bin.")) }
    }

    func restore(_ id: String) {
        change { try replica.restoreRecipe(id: id, now: now()) }
    }

    /// The only thing that deletes a recipe for good: its photos go with it.
    func emptyBin() {
        let photos = bin.flatMap { replica.recipePhotosOf(recipe: $0.id) }.compactMap { try? replica.recipePhotoManifest(id: $0.id) }
        change { _ = try replica.emptyRecipeBin(now: now()) }
        photos.forEach(PhotoChunks.forget)
    }

    // -------------------------------------------------------------- settings

    /// The language every recipe is written in once it is read, on every
    /// device of the account. Throws what the core refuses, in words.
    func setLanguage(_ language: String) throws {
        try replica.setRecipeLanguage(language: language, now: now())
        stored()
    }

    /// What a model is called, whether or not it is still there.
    func modelName(_ id: String) -> String {
        id.isEmpty ? "The model" : replica.recipeModelName(id: id)
    }

    /// The providers that have no model to offer and are not the chosen
    /// one's, each by the model that stands for it: chosen, it leads to
    /// that provider's key.
    var withoutModels: [String] {
        [false, true].map { replica.defaultRecipeModel(openai: $0) }.filter { id in
            id != settings.model && !models.contains { $0.id == id }
        }
    }

    /// Asks each provider there is a key for which models it has now, with
    /// that key and nothing else. The list is kept on this device; where a
    /// provider gives none, the one from before stays, and nothing is said.
    func refreshModels() {
        for request in replica.recipeModelRequests() {
            Task { [weak self] in
                guard let answer = try? await Self.ask(request.url, headers: request.headers, body: nil, patience: listPatience),
                      let self, self.replica.takeRecipeModels(request: request, response: answer, now: now())
                else { return }
                // Nothing of it is for the server: no sync follows.
                self.storeQuietly()
                self.refresh()
            }
        }
    }

    /// Which of `models` reads the recipes.
    func setModel(_ model: String) {
        // The one that is chosen but gone is in the picker too: tapped again, it changes nothing.
        guard model != settings.model else { return }
        change { try replica.setRecipeModel(model: model, now: now()) }
    }

    /// Keeps the API key recipes are read with, or forgets it when it is
    /// empty. It is kept as everything of the account is: encrypted, on
    /// the account's devices alone. Throws what is no key, in words.
    func setKey(_ key: String) throws {
        try replica.setRecipeKey(key: key, now: now())
        stored()
        // Another key may have other models.
        if !key.isEmpty { refreshModels() }
    }

    // --------------------------------------------------------------- reading

    /// Reads a recipe from photos of its pages, from a photo of
    /// a dish, from a text or from the address of a page. `text` is the
    /// text, the address, or what there is to say about the photos. What
    /// is sent goes from this device straight to the selected provider, with the
    /// account's key; the mysync server has no part in it. The core writes
    /// what is sent and reads what comes back; here it is only carried.
    /// Nothing is stored: what comes back fills the form in, to be checked.
    /// Throws, in words, what the core refuses and what the model answers
    /// that is no recipe.
    func scan(source: RecipeOrigin, text: String, pictures: [Data], model: String) async throws -> ScannedRecipe {
        var small: [RecipePicture] = []
        for picture in pictures {
            // Resize only the copy sent for reading.
            let made = await Task.detached {
                smallPicture(from: picture, side: recipePictureSide(), limit: recipePictureLimit())
            }.value
            guard let made else { throw PhotoProblem(text: "A picture could not be read.") }
            small.append(RecipePicture(mime: "image/jpeg", bytes: made))
        }
        try Task.checkCancellation()
        guard replica.recipeSettings().model == model else {
            throw PhotoProblem(text: "The model changed. Check the provider and try again.")
        }
        var request = try replica.scanRecipeRequest(source: source, text: text, pictures: small)
        while true {
            let answer = try await Self.ask(request.url, headers: request.headers, body: request.body, patience: patience)
            try Task.checkCancellation()
            switch try readRecipeScan(request: request, response: answer) {
            case let .done(scanned): return scanned
            // Claude paused while fetching a page: asked again, it goes on.
            case let .more(next): request = next
            }
        }
    }

    /// Carries one request to the provider and its answer back: a POST of
    /// `body`, or a GET where there is none. An answer that never came has
    /// status 0, which the core says in words. It goes to an encrypted
    /// address only, and follows no redirect to anywhere else.
    private nonisolated static func ask(
        _ address: String, headers: [ModelHeader], body: String?, patience: TimeInterval
    ) async throws -> Response {
        guard let url = credentialURL(address) else { return Response(status: 0, body: "") }
        var call = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: patience)
        call.httpMethod = body == nil ? "GET" : "POST"
        call.httpBody = body.map { Data($0.utf8) }
        call.httpShouldHandleCookies = false
        for header in headers {
            call.setValue(header.value, forHTTPHeaderField: header.name)
        }
        do {
            let (data, answer) = try await credentialData(for: call, with: outside)
            let status = (answer as? HTTPURLResponse)?.statusCode ?? 0
            return Response(status: UInt16(clamping: status), body: String(decoding: data, as: UTF8.self))
        } catch let error as URLError where error.code == .timedOut {
            throw PhotoProblem(text: "The model took too long to answer. Try again.")
        } catch {
            // Stopped by the cook: that is no answer.
            if Task.isCancelled || (error as? URLError)?.code == .cancelled { throw CancellationError() }
            return Response(status: 0, body: "")
        }
    }

    // ---------------------------------------------------------------- photos

    /// The photos kept with a recipe, in the order they were added.
    func photos(of recipe: String) -> [RecipePhoto] {
        replica.recipePhotosOf(recipe: recipe)
    }

    /// Every photo of a recipe that is not in the bin, the newest first.
    var photos: [RecipePhoto] {
        replica.recipePhotos()
    }

    /// The small picture of a photo: it is on this device with the photo's
    /// entry, so a grid of them needs no server.
    func thumb(of photo: RecipePhoto) -> UIImage? {
        thumb(photo.id)
    }

    /// The picture a recipe shows in the lists and on its own screen: the
    /// small picture of one of its photos; nil when it has none.
    func picture(of recipe: Recipe) -> UIImage? {
        recipe.picture.isEmpty ? nil : thumb(recipe.picture)
    }

    private func thumb(_ id: String) -> UIImage? {
        let name = id as NSString
        if let known = thumbs.object(forKey: name) { return known }
        guard let bytes = replica.recipePhotoThumb(id: id), let image = UIImage(data: bytes) else { return nil }
        thumbs.setObject(image, forKey: name)
        return image
    }

    /// Makes one of a recipe's photos the picture it shows.
    func setPicture(of recipe: String, to photo: String) {
        change { try replica.setRecipePicture(id: recipe, photo: photo, now: now()) }
    }

    /// Keeps a picture with a recipe, as it was taken: sealed and sent to
    /// the server chunk by chunk, which needs the server. `role` says
    /// whether it shows the dish or a page the recipe was read from.
    /// Throws, in words, a picture that cannot be read or is too large, a
    /// server that cannot be reached and what the core refuses.
    func addPhoto(to recipe: String, picture: Data, role: RecipePhotoRole) async throws {
        sendingPhotos += 1
        defer { sendingPhotos -= 1 }
        guard let ready = await Task.detached(operation: { photoToKeep(from: picture) }).value else {
            throw PhotoProblem(text: "That picture could not be read.")
        }
        guard UInt64(ready.bytes.count) <= bookPhotoLimit() else {
            throw PhotoProblem(text: "A photo takes \(bookPhotoLimit() / 1024 / 1024) MB at most.")
        }
        // Before anything is sent: a recipe that is gone keeps no photo.
        guard replica.recipe(id: recipe) != nil else { throw PhotoProblem(text: "The recipe is no longer there.") }
        // What is sent is written down first, and stored: chunks that end
        // up with no photo (the server is full, the connection drops, the
        // recipe went meanwhile, the app is closed) are on the server all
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
        _ = try replica.addRecipePhoto(recipe: recipe, manifest: manifest, thumb: ready.thumb, role: role, now: now())
        kept = true
    }

    /// Keeps the pictures a recipe was read from with it, one after the
    /// other, while the cook goes on: the form that asked is gone by then.
    /// What could not be kept is said once they are through.
    func keepPhotos(with recipe: String, pictures: [Data], role: RecipePhotoRole) {
        guard !pictures.isEmpty else { return }
        // All of them count as on their way from the start.
        sendingPhotos += pictures.count
        Task {
            var (failed, why) = (0, "")
            for picture in pictures {
                // `addPhoto` counts the one it sends itself.
                sendingPhotos -= 1
                do {
                    try await addPhoto(to: recipe, picture: picture, role: role)
                } catch {
                    failed += 1
                    why = photoProblem(error)
                }
            }
            if failed == 0 {
                say(pictures.count == 1 ? "Photo kept with the recipe." : "\(pictures.count) photos kept with the recipe.")
            } else if pictures.count == 1 {
                problem = "The photo was not kept with the recipe. \(why)"
            } else {
                problem = "\(failed) of \(pictures.count) photos were not kept with the recipe. \(why)"
            }
        }
    }

    /// A photo itself: fetched from the server chunk by chunk and opened
    /// here. What was fetched is kept, sealed, so that the photo shows
    /// again without the server.
    func photo(_ id: String) async throws -> Data {
        let manifest = try replica.recipePhotoManifest(id: id)
        return try await PhotoChunks(info: info).fetch(manifest)
    }

    /// Deletes a photo, for good: it does not go through the bin. What the
    /// server keeps of it goes after the next sync.
    func deletePhoto(_ id: String) {
        let manifest = try? replica.recipePhotoManifest(id: id)
        change { try replica.deleteRecipePhoto(id: id, now: now()) }
        thumbs.removeObject(forKey: id as NSString)
        if let manifest { PhotoChunks.forget(manifest) }
    }

    /// The server keeps a photo's sealed chunks until a device names them,
    /// which only a device can. It is asked once it has the deletion, after
    /// a sync that left nothing to fetch. The files app does the same for
    /// its files (`removeDeleted` in Files/FilesModel.swift), and the books
    /// app for its photos.
    private func removeDeleted() {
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
            // Room was made on the server: what waited for it, as a photo
            // the account was too full to take, is sent again at once.
            if replica.fileRemovals().count < waiting, replica.unsent() > 0 { syncSoon(after: 0) }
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
        removeDeleted()
    }

    /// The photos this device fetched leave it with the recipes.
    override func signOut() {
        PhotoChunks.forgetAll()
        super.signOut()
    }

    // ----------------------------------------------------------------- views

    /// Keeps a search under a name, with the order its recipes are shown
    /// in: a new view without an id, which needs a name and a search. Of a
    /// view that is there, only what is given is written, and what is nil
    /// stays as it is now: a form says what was changed on it, so that
    /// what another device changed meanwhile is not put back. Throws what
    /// the core refuses, in words, such as a view with no name.
    @discardableResult
    func saveView(_ id: String?, name: String?, queryJson: String?, order: RecipeOrder?) throws -> String {
        let saved = try replica.saveRecipeView(
            id: id, name: name, queryJson: queryJson, sort: order?.sort, descending: order?.descending, now: now()
        )
        stored()
        return saved
    }

    /// Shows a view's recipes in another order. The order is the view's
    /// own: it goes to the other devices with it. Its name and its search
    /// stay as they are now.
    func reorder(_ view: SavedRecipeView, _ order: RecipeOrder) {
        change {
            _ = try replica.saveRecipeView(
                id: view.id, name: nil, queryJson: nil, sort: order.sort, descending: order.descending, now: now()
            )
        }
    }

    /// Deletes a view for good. Only the view: its recipes are not touched.
    func deleteView(_ id: String) {
        change { try replica.deleteRecipeView(id: id, now: now()) }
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
        case let .trashed(id): change { try replica.restoreRecipe(id: id, now: now()) }
        }
    }

    // ---------------------------------------------------------------- export

    /// Every recipe that is not in the bin, as JSON. Photos are left out,
    /// and so is the API key. Nothing in it is encrypted.
    func exportJson() -> Data {
        Data(replica.exportRecipesJson().utf8)
    }

    override func refresh() {
        super.refresh()
        counts = replica.recipeCounts()
        settings = replica.recipeSettings()
        models = replica.recipeModels()
        tags = replica.recipeTags()
        // A view whose search this version cannot read is not shown.
        views = replica.recipeViews().filter { $0.queryJson != nil }
        bin = replica.recipeBin()
    }

    /// Only what touched a recipe is this app's to say.
    override func synced(_ outcome: SyncOutcome) {
        if !outcome.recipeNotice.isEmpty { notice = outcome.recipeNotice }
        guard !outcome.more else { return }
        // A photo that was added here to a recipe another device deleted
        // for good meanwhile shows nowhere: it goes, now that this device
        // has seen the deletion.
        if let dropped = try? replica.dropLostRecipeParts(now: now()), dropped > 0 {
            thumbs.removeAllObjects()
            stored()
        }
        // The server has the deletions now: it can let go of the photos that went with them.
        removeDeleted()
    }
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

/// "1 recipe", "3 recipes".
func howManyRecipes(_ count: some BinaryInteger) -> String {
    "\(count) recipe\(count == 1 ? "" : "s")"
}

/// "1 photo", "3 photos".
func howManyPhotos(_ count: some BinaryInteger) -> String {
    "\(count) photo\(count == 1 ? "" : "s")"
}

/// What the core says, as a sentence.
func sentence(_ error: Error) -> String {
    let text = words(error)
    return text.hasSuffix(".") ? text : text.prefix(1).uppercased() + text.dropFirst() + "."
}

/// "25 min", "1 h 10 min".
func minutesText(_ minutes: UInt32) -> String {
    if minutes < 60 { return "\(minutes) min" }
    return minutes % 60 == 0 ? "\(minutes / 60) h" : "\(minutes / 60) h \(minutes % 60) min"
}

/// Where a recipe came from, in words; nil for one that was typed in.
func originText(_ origin: RecipeOrigin) -> String? {
    switch origin {
    case .typed: return nil
    case .paper: return "Read from a photo of the recipe"
    case .dish: return "Suggested from a photo of the dish: a guess at how it is made, not the recipe it was cooked from"
    case .text: return "Read from text"
    case .link: return "Read from a web page"
    }
}

/// Where a page is, as it is said: "example.org" for "https://www.example.org/soup".
func hostName(of link: URL) -> String {
    let host = link.host ?? link.absoluteString
    return host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
}

/// Whether a recipe's source is the address of a page, which can be followed.
func linkOf(_ source: String) -> URL? {
    guard source.hasPrefix("https://") || source.hasPrefix("http://"), !source.contains(where: \.isWhitespace) else { return nil }
    return URL(string: source)
}
