import Foundation
import MysyncCore

/// What an account keeps on this device, for every app: the core's replica,
/// stored as the core asks to have it stored, and the sync. The notes
/// (NotesModel), the logins (VaultModel), the tasks (TasksModel) and the
/// contacts (ContactsModel) are each
/// a layer of their own on top of this. The web apps' counterpart is app-web/src/sync.js.
@MainActor
class SyncedModel: ObservableObject {
    enum Connection: Equatable {
        case ok, offline
        case problem(String)
    }

    private static let editSyncDelay = 1.5
    private static let idleSyncInterval = 20.0
    private static let wakeRetryDelay = 1.0

    let info: SessionInfo
    let replica: Replica
    let session: Session
    private let store: RecordStore

    /// Number of changes not yet confirmed by the server.
    @Published private(set) var unsent: UInt32 = 0
    @Published private(set) var theme = "system"
    @Published private(set) var syncing = false
    @Published private(set) var connection = Connection.ok
    /// Nothing is stored here yet, and no sync has said that this is all there is.
    @Published private var first = false
    /// Something a sync did that the user should hear about.
    @Published var notice: String?
    /// What was just done, shown briefly.
    @Published private(set) var said: String?
    private var saying: Task<Void, Never>?

    /// The server no longer knows this session: sign in again.
    var sessionEnded: () -> Void = {}

    private var again = false
    /// `adopt` was asked for during a sync, and waits for its end.
    private var adopting = false
    private var pending: Task<Void, Never>?
    private var ticker: Task<Void, Never>?
    private var retryOnWake = false

    /// `folder` is for an app whose records are read by an extension too; see RecordStore.
    init(info: SessionInfo, folder: URL? = nil) throws {
        self.info = info
        store = try RecordStore(server: info.server, username: info.username, folder: folder)
        let records = try store.all()
        replica = try Replica(masterKey: info.masterKey, records: records)
        session = Session(info: info)
        first = records.isEmpty
        refresh()
    }

    /// Which app this is, for the account screen's sync times.
    var app: SyncedApp { fatalError("a layer says which app it is") }
    /// When the time was last written: once a minute is enough for what it shows.
    private var lastWritten: Date?

    /// The account's own requests, for the account screen.
    var account: Account { Account(session: session) }

    /// Reads from the replica what the screens show. A layer adds its own.
    func refresh() {
        unsent = replica.unsent()
        let choice = replica.theme()
        if theme != choice { theme = choice }
    }

    func setTheme(_ choice: String) {
        change { try replica.setTheme(theme: choice, now: now()) }
    }

    /// A sync is done; a layer says here what its user should hear of it.
    func synced(_ outcome: SyncOutcome) {}

    /// The server answered a sync and would not take it, as it does when
    /// the account is full; a layer does here what it can about that.
    func syncRefused() {}

    /// The status the server refused the last such sync with: 507 where it
    /// has no room.
    private(set) var refusedWith: UInt16 = 0

    /// Says what just happened, for a few seconds.
    func say(_ text: String) {
        said = text
        saying?.cancel()
        saying = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 3_000_000_000)
            if !Task.isCancelled { self?.said = nil }
        }
    }

    /// Makes a change to the replica and stores it.
    func change(_ make: () throws -> Void) {
        do {
            try make()
        } catch {
            connection = .problem(words(error))
        }
        // Whatever the change did before it failed is stored all the same.
        stored()
    }

    /// Every change goes to disk before anything else happens with it.
    func stored() {
        do {
            try store.save(replica)
        } catch {
            connection = .problem("Changes cannot be saved on this device (\(words(error))).")
        }
        refresh()
        syncSoon(after: Self.editSyncDelay)
    }

    /// Stores what the replica wants stored, and throws where that fails:
    /// for what must not go on unless it is on disk. No sync follows.
    func storeOrThrow() throws {
        try store.save(replica)
    }

    /// Stores what the replica keeps beside its items, which is nothing to
    /// send: no sync follows.
    func storeQuietly() {
        do {
            try store.save(replica)
        } catch {
            connection = .problem("Changes cannot be saved on this device (\(words(error))).")
        }
    }

    /// Takes in what an extension of the app stored beside the app's own
    /// records while the app was running: the passkey the vault's AutoFill
    /// extension made. The app then shows it and sends it like a change of
    /// its own. Not in the middle of a sync, whose records are not all
    /// stored yet: then right after it.
    func adopt() {
        if syncing {
            adopting = true
            return
        }
        adopting = false
        do {
            // What is stored is first made all this replica knows, so that
            // only what somebody else wrote is new to it.
            try store.save(replica)
            guard replica.adopt(records: try store.all()) > 0 else { return }
        } catch {
            return
        }
        refresh()
        syncSoon(after: 0)
    }

    // ------------------------------------------------------------------ sync

    /// Syncs now and every 20 seconds, for as long as the app is in front.
    func start() {
        ticker?.cancel()
        retryOnWake = true
        if connection == .offline { connection = .ok }
        ticker = Task { [weak self] in
            while !Task.isCancelled {
                self?.syncSoon(after: 0)
                try? await Task.sleep(nanoseconds: UInt64(Self.idleSyncInterval * 1e9))
            }
        }
    }

    func stop() {
        retryOnWake = false
        ticker?.cancel()
        pending?.cancel()
    }

    /// The app is leaving the screen. What is not on the server yet is sent
    /// once more first; it is on this device either way.
    func leave() {
        stop()
        // And iOS is asked for a moment to sync in while the app is away.
        BackgroundSync.schedule()
        guard unsent > 0 else { return }
        whileLeaving { [weak self] in await self?.sync() }
    }

    /// With `fetching`, the sync takes in what the server has that is new
    /// and sends nothing that waits here. That is for after the server
    /// refused a sync for what it carried, as it does when the account is
    /// full: the device then never hears what the others did, and a layer
    /// may have to before it can make room (`removeLeftPictures` in
    /// Notes/NotesModel.swift). `synced` then hears in `more` only whether
    /// there is more to fetch, and the pages that are left follow by
    /// themselves.
    func syncSoon(after seconds: Double, fetching: Bool = false) {
        pending?.cancel()
        pending = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9))
            if Task.isCancelled { return }
            // On its own, so that a later syncSoon cannot cut a sync short.
            Task { await self?.sync(fetching: fetching) }
        }
    }

    /// iOS gave the app a moment while it is out of sight (BackgroundSync):
    /// syncs until nothing more is to send or to fetch, the server cannot be
    /// reached, or the moment is over. The time of it is written as after
    /// any sync, and a layer hears of it in `refresh` and `synced`.
    func syncInBackground() async {
        // The ticker is for the front; opening the model started it.
        stop()
        adopt()
        await syncUntilCaughtUp()
    }

    // An import also needs to drain outstanding pages, without stopping
    // the foreground ticker or starting a second concurrent sync.
    func syncUntilCaughtUp() async {
        // This immediate sync replaces the delayed one requested by stored().
        pending?.cancel()
        repeat {
            // One sync at a time: the ticker's last may still be on its way.
            while syncing {
                try? await Task.sleep(nanoseconds: 100_000_000)
                if Task.isCancelled { return }
            }
            again = false
            await sync(chained: false)
        } while again && connection == .ok && !Task.isCancelled
    }

    /// `chained` syncs again by itself when there is more; without it the
    /// caller does, on seeing `again`. `fetching`: see `syncSoon`.
    private func sync(chained: Bool = true, fetching: Bool = false) async {
        if syncing {
            again = true
            return
        }
        syncing = true
        var fetchMore = false
        var retry = false
        let (replica, session, store) = (replica, session, store)
        do {
            // Sealing and opening records is work: not for the main thread.
            let work = Task.detached {
                let request = try fetching ? session.fetchRequest(replica: replica) : session.syncRequest(replica: replica)
                // What is about to go out is marked, and the mark on disk,
                // before it goes. Should the app be stopped before the
                // answer, the replica still knows its own change when the
                // server hands it back, and does not take it for another
                // device's. A write that fails is tried again, and reported,
                // by the one after the answer.
                try? store.save(replica)
                let answer = await send(request)
                // After a failure nothing is lost: every change stays unsent.
                // What was sent is remembered, should the server have taken it.
                let outcome = Result { try session.finishSync(replica: replica, response: answer) }
                try store.save(replica)
                return try outcome.get()
            }
            // Out of time in the background: the request is given up rather
            // than waited for, which the core takes as the server not reached.
            let outcome = try await withTaskCancellationHandler { try await work.value } onCancel: { work.cancel() }
            connection = .ok
            // More to send or to fetch, as after a large import or on a new device.
            if !outcome.more {
                first = false
            } else if fetching {
                fetchMore = true
            } else {
                again = true
            }
            let now = Date()
            if now.timeIntervalSince(lastWritten ?? .distantPast) >= 60 {
                SyncTimes.save(app, at: now, for: info)
                lastWritten = now
            }
            refresh()
            synced(outcome)
        } catch let MysyncError.Failed(status, message, unreachable, _, _) {
            if status == 401 {
                // Everything stays on this device, unsent changes included.
                syncing = false
                stop()
                sessionEnded()
                return
            }
            // A cancelled background refresh says nothing about reachability.
            if !unreachable {
                connection = .problem(message)
            } else if !Task.isCancelled {
                // iOS may still be bringing the network back up. Give the
                // first foreground sync one more try before reporting it.
                retry = retryOnWake
                if !retry { connection = .offline }
            }
            // The server answered, and would not take the sync: an app may
            // know something to do about that, as where the account is full.
            // Not for a sync that only fetched: a layer asks for that one
            // because of a refusal, and is not to be asked in turn.
            if !unreachable, !fetching {
                refusedWith = status
                syncRefused()
            }
        } catch {
            connection = .problem(error.localizedDescription)
        }
        if !Task.isCancelled { retryOnWake = false }
        syncing = false
        if adopting { adopt() }
        if again, chained || retry {
            // A sync that was asked for meanwhile fetches too, and sends.
            // Clear again on a wake retry so the background loop cannot retry immediately.
            again = false
            syncSoon(after: retry ? Self.wakeRetryDelay : 0)
        } else if fetchMore {
            syncSoon(after: 0, fetching: true)
        } else if retry {
            syncSoon(after: Self.wakeRetryDelay, fetching: fetching)
        }
    }

    /// Signing out: ends the session on the server, if it can be reached, and
    /// removes this account's records from this app.
    func signOut() {
        stop()
        sessionEnded = {}
        let request = session.logoutRequest()
        Task.detached { _ = await send(request) }
        store.erase()
        SyncTimes.clear()
        BackgroundSync.cancel()
    }

    /// What the account holds is still on its way to this device for the
    /// first time: an empty list is not yet an empty account. Not while the
    /// server cannot be reached; the status says that instead.
    var fetching: Bool { first && connection == .ok }

    /// The sync in a few words, as the core puts it; nothing when all is saved.
    var status: String? {
        if connection == .offline, unsent == 0 { return "Server unreachable" }
        var problem = ""
        if case let .problem(text) = connection { problem = text }
        let status = syncStatus(unsent: unsent, syncing: syncing, fetching: fetching, offline: connection == .offline, problem: problem)
        return status.kind == "ok" ? nil : status.text
    }
}

/// "at 21:30", "yesterday at 21:30", "on 3 Dec at 21:30": when, in a few
/// words, as the web apps say it too.
func syncedWhen(_ date: Date, now: Date = Date()) -> String {
    let calendar = Calendar.current
    let time = date.formatted(date: .omitted, time: .shortened)
    if date > now || calendar.isDate(date, inSameDayAs: now) { return "at \(time)" }
    if let yesterday = calendar.date(byAdding: .day, value: -1, to: now), calendar.isDate(date, inSameDayAs: yesterday) {
        return "yesterday at \(time)"
    }
    let day = calendar.isDate(date, equalTo: now, toGranularity: .year)
        ? date.formatted(.dateTime.day().month(.abbreviated))
        : date.formatted(.dateTime.day().month(.abbreviated).year())
    return "on \(day) at \(time)"
}
