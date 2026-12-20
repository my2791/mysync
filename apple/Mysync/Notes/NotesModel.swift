import Combine
import Foundation
import MysyncCore

/// The notes on this device: what the core knows about notes, on top of the
/// replica and the sync both apps share (SyncedModel). The web app's
/// counterpart is app-web/src/notes/notes.js.
@MainActor
final class NotesModel: SyncedModel {
    override var app: SyncedApp { .notes }

    /// Every note that is not in the bin, the most recently changed first.
    @Published private(set) var notes: [Note] = []
    /// The notes in the bin, the most recently binned first.
    @Published private(set) var bin: [Note] = []
    /// Every tag in use, with how many notes carry it.
    @Published private(set) var tags: [TagCount] = []
    /// The saved searches, each with how many notes it finds.
    @Published private(set) var views: [SavedView] = []
    /// The account's settings, the same on every device.
    @Published private(set) var settings = MysyncCore.Settings(typingAssistance: true, halfStars: false)
    /// The ids of the notes a sync brought a newer version of.
    let changedBySync = PassthroughSubject<[String], Never>()
    /// The pictures the notes show (NotePictures.swift).
    private(set) lazy var pictures = NotePictureStore(replica: replica, info: info)
    /// Whether the server is being asked to remove what a picture left on it.
    private var removing = false
    /// It is not asked again before this: it could not be reached, or cannot remove.
    private var removeAfter = Date.distantPast

    func note(_ id: String) -> Note? {
        replica.note(id: id)
    }

    /// A new, empty note; gives back its id.
    func create(title: String = "", tags: [String] = []) -> String? {
        var id: String?
        change { id = try replica.createNote(title: title, text: "", tags: tags, now: now()) }
        return id
    }

    /// Every version of a note the server has, newest first.
    func history(_ id: String) async throws -> [NoteVersion] {
        let (replica, session) = (replica, session)
        // Opening each version is work: not for the main thread.
        return try await Task.detached {
            let answer = try await sendHistory(session, id: id)
            return try session.history(replica: replica, id: id, response: answer)
        }.value
    }

    /// Makes the note what it was in an earlier version. That is one more
    /// change: the versions in between stay in the history.
    func restore(_ id: String, to version: Note) {
        change { _ = try replica.editNote(id: id, title: version.ownTitle, text: version.text, tags: version.tags, now: now()) }
    }

    /// The notes whose text links to this one.
    func linkingTo(_ id: String) -> [Note] {
        replica.linkingTo(id: id)
    }

    /// Changes a note's title or its text; what is left out stays as it is.
    func edit(_ id: String, title: String? = nil, text: String? = nil) {
        change { _ = try replica.editNote(id: id, title: title, text: text, tags: nil, now: now()) }
    }

    /// What was typed into a note's text: `shown` is what the editor held
    /// before, `typed` what it holds now. Gives back the text the note has
    /// afterwards. That is `typed`, unless a sync changed the note a moment
    /// ago and the editor has not shown it yet: then it is the two combined,
    /// and the editor shows that instead of writing over what the sync brought.
    func typed(_ id: String, shown: String, typed: String) -> String {
        var text = typed
        change { text = try replica.typeNote(id: id, shown: shown, typed: typed, now: now()) }
        return text
    }

    func setTags(_ id: String, _ tags: [String]) {
        change { _ = try replica.editNote(id: id, title: nil, text: nil, tags: tags, now: now()) }
    }

    /// Several notes at once; each gives back how many it changed.
    func trashAll(_ ids: [String]) -> UInt32 {
        var count: UInt32 = 0
        change { count = try replica.trashAll(ids: ids, now: now()) }
        return count
    }

    func restoreAll(_ ids: [String]) -> UInt32 {
        var count: UInt32 = 0
        change { count = try replica.restoreAll(ids: ids, now: now()) }
        return count
    }

    /// Adds a tag to the notes, or takes it off them.
    func tagAll(_ ids: [String], tag: String, add: Bool) -> UInt32 {
        var count: UInt32 = 0
        change { count = try replica.tagAll(ids: ids, tag: tag, add: add, now: now()) }
        return count
    }

    /// The ids of the notes a search finds; what matches is the core's to say.
    func matching(_ queryJson: String) -> Set<String> {
        Set((try? replica.matching(queryJson: queryJson)) ?? [])
    }

    /// Keeps a search under a name; `id` is the view it replaces, if any.
    func saveView(_ id: String?, name: String, queryJson: String) -> String? {
        var saved: String?
        change { saved = try replica.saveView(id: id, name: name, queryJson: queryJson, now: now()) }
        return saved
    }

    func deleteView(_ id: String) {
        change { try replica.deleteView(id: id, now: now()) }
    }

    /// Deleting: the note goes to the bin and stays there.
    func trash(_ id: String) {
        change { try replica.trash(id: id, now: now()) }
    }

    func restore(_ id: String) {
        change { try replica.restore(id: id, now: now()) }
    }

    /// The only thing that deletes for good.
    func emptyBin() {
        change { _ = try replica.emptyBin(now: now()) }
    }

    override func refresh() {
        super.refresh()
        notes = replica.notes()
        bin = replica.bin()
        tags = replica.tags()
        views = replica.views().filter { $0.queryJson != nil }
        settings = replica.settings()
    }

    override func synced(_ outcome: SyncOutcome) {
        pictures.synced()
        if !outcome.changed.isEmpty { changedBySync.send(outcome.changed) }
        if !outcome.noteNotice.isEmpty { notice = outcome.noteNotice }
        // Also the first sync after the app was closed in the middle of a picture.
        if !outcome.more { removeLeftPictures() }
    }

    /// The account may be full of what a picture that stopped left on the
    /// server, and nothing here syncs until that is gone: so the server is
    /// asked to remove it now, and not only after a sync that worked.
    override func syncRefused() {
        // The server answers again: a try that found it unreachable is no reason to wait.
        if removeAfter != .distantFuture { removeAfter = .distantPast }
        removeLeftPictures(full: refusedWith == 507)
    }

    /// A picture that stopped on its way (the server is full, the
    /// connection drops, the app is closed) leaves chunks on the server
    /// that no file names, counted toward the account's limit. The upload
    /// wrote them down (`addPicture` in NotePictures.swift), and the server
    /// is asked to remove them: at once, after a sync, and when it refuses
    /// one. The books app does the same for its photos (`removeDeleted` in
    /// Books/BooksModel.swift).
    ///
    /// The server removes nothing for a device that has not seen all of
    /// the account (409), which another device may have changed meanwhile.
    /// After a sync that worked this device has; after one the server
    /// refused because it is `full` it may not, and the sync that would
    /// show it what changed is the very one refused, for what it carries.
    /// So where the server was asked and what was left is still there,
    /// what is new is fetched and nothing sent. The removal follows that
    /// sync as it follows any (`synced`), and then what waits here is sent.
    func removeLeftPictures(full: Bool = false) {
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
                // Unreachable or failing: what was left stays listed for a later try.
                removeAfter = Date().addingTimeInterval(5 * 60)
            }
            removing = false
            storeQuietly()
            if replica.fileRemovals().count < waiting {
                // Room was made on the server: what waited for it is sent again at once.
                if replica.unsent() > 0 { syncSoon(after: 0) }
            } else if full, Date() >= removeAfter {
                // A sync that only fetches is not answered with `syncRefused`:
                // nothing here asks for one a second time.
                syncSoon(after: 0, fetching: true)
            }
        }
    }

    /// What importing a backup the core has read would do, in words.
    func importSummary(_ backup: Backup) -> ImportSummary {
        replica.importSummary(backup: backup)
    }

    /// Brings in the backup's notes that are not here yet; says how many.
    func importNotes(_ backup: Backup) -> UInt32 {
        var count: UInt32 = 0
        change { count = try replica.importNotes(backup: backup) }
        return count
    }

    /// Every note that is not in the bin as a zip of Markdown files; the
    /// core says what is in it. Nothing in it is encrypted.
    func exportZip() -> Data {
        replica.exportZip()
    }

    func setTypingAssistance(_ on: Bool) {
        change { try replica.setTypingAssistance(on: on, now: now()) }
    }
}
