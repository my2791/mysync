import FileProvider
import Foundation
import MysyncCore
import UniformTypeIdentifiers
import UIKit
import OSLog

/// Nothing of a file is sent while this device cannot store which chunks it sends.
private struct NotStored: LocalizedError {
    let reason: String
    var errorDescription: String? { "Changes cannot be saved on this device (\(reason)), so the file was not sent." }
}

@MainActor
final class FilesModel: SyncedModel {
    override var app: SyncedApp { .files }
    @Published var items: [LibraryItem] = []
    @Published var busy = false
    @Published private(set) var progress = 0.0

    // Avoid rebuilding the library list on every chunk of a long transfer.
    private func report(_ fraction: Double) {
        if fraction == 1 || fraction - progress >= 0.01 { progress = fraction }
    }

    @Published var failure: String?
    @Published var folderProgress: FolderImport.Progress?
    @Published private(set) var importPaused = false
    private var savedImport: SavedImport?
    private var checkedImport = false
    private var retrySource: (URL, String)?
    private var importTask: Task<Void, Never>?
    var importing: Bool { importTask != nil }
    /// Live items by parent and name, rebuilt with `items`.
    private var index: [String: [LibraryItem]] = [:]
    private var timings: ImportTimings?
    private var commit: Task<Void, Error>?
    /// Destinations created since the last full library refresh.
    private var added: [String: FolderImport.Destination] = [:]
    private var unstored = 0

    private static func key(_ parent: String, _ name: String) -> String { parent + "/" + name }

    /// The server is being asked to remove the data of files deleted for good.
    private var removing = false
    /// Not asked again before this: it failed, or cannot remove data yet.
    private var removeAfter = Date.distantPast

    @Published private(set) var providerProblem: String?
    private var rescanRequested = false
    private var notifying = false
    private var needsSignal = false
    private var needsRescan = false

    func syncNow() {
        rescanRequested = true
        syncSoon(after: 0)
    }

    override func synced(_ outcome: SyncOutcome) {
        // The extension sees only server-confirmed changes. Wait for the
        // final page before asking for a manual rebuild of the entire tree.
        if outcome.pushed > 0 || !outcome.changed.isEmpty { needsSignal = true }
        // Remote edits can change the destination while a file is in flight.
        if importing, !outcome.changed.isEmpty { rebuildLibrary() }
        if !outcome.more {
            removeDeleted()
            restoreImport()
            if rescanRequested {
                rescanRequested = false
                needsRescan = true
            }
        }
        notifyFiles()
    }

    // One request at a time. Changes arriving during a request get another
    // pass, and a failed signal is retried on the next successful sync.
    private func notifyFiles() {
        guard !notifying, needsSignal || needsRescan else { return }
        notifying = true
        whileLeaving { [weak self] in
            guard let self else { return }
            defer { self.notifying = false }
            while self.needsSignal || self.needsRescan {
                guard Keychain.load()?.token == self.info.token else { return }
                self.needsSignal = false
                do {
                    let domain = FilesDomain.domain(self.info)
                    guard let manager = NSFileProviderManager(for: domain) else {
                        throw NSFileProviderError(.providerNotFound)
                    }
                    if self.needsRescan {
                        try Data().write(to: FilesDomain.rescanMarker(domain), options: .atomic)
                        self.needsRescan = false
                    }
                    try await manager.signalEnumerator(for: .workingSet)
                    self.providerProblem = nil
                } catch {
                    self.needsSignal = true
                    self.providerProblem = "Apple Files could not refresh (\(error.localizedDescription))."
                    return
                }
            }
        }
    }

    /// The server keeps a file's encrypted data until a device names the
    /// chunks, which only a device can read. It is asked once it has the
    /// deletion: an edit made on another device wins over a deletion, and
    /// then the file keeps its data. What an upload that stopped has sent
    /// goes the same way (`uploadFile`). The web apps' counterpart is
    /// `removeDeleted` in app-web/src/files/files.js.
    ///
    /// The server removes nothing for a device that has not seen all of
    /// the account (409), which another device may have changed meanwhile.
    /// After a sync that worked this device has; after one the server
    /// refused because it is `full` it may not, and the sync that would
    /// show it what changed is the very one refused, for what it carries.
    /// So where the server was asked and what was left is still there,
    /// what is new is fetched and nothing sent. The removal follows that
    /// sync as it follows any (`synced`), and then what waits here is
    /// sent. Notes does the same for its pictures (`removeLeftPictures`).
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
                // Unreachable or failing: the files stay listed for a later try.
                removeAfter = Date().addingTimeInterval(5 * 60)
            }
            removing = false
            storeQuietly()
            if replica.fileRemovals().count < waiting {
                // Room was made on the server: what waited for it, as a file
                // the account was too full to take, is sent again at once.
                if replica.unsent() > 0 { syncSoon(after: 0) }
            } else if full, Date() >= removeAfter {
                // A sync that only fetches is not answered with `syncRefused`:
                // nothing here asks for one a second time.
                syncSoon(after: 0, fetching: true)
            }
        }
    }

    /// The account may be full of what an upload that stopped left on the
    /// server, and nothing here syncs until that is gone: so the server is
    /// asked to remove it now, and not only after a sync that worked. Only
    /// what uploads left behind is asked about while something is unsent
    /// (the core sees to that); the files deleted for good wait as always.
    override func syncRefused() {
        // The server answers again: a try that found it unreachable is no reason to wait.
        if removeAfter != .distantFuture { removeAfter = .distantPast }
        removeDeleted(full: refusedWith == 507)
    }

    override func refresh() {
        super.refresh()
        if !importing { rebuildLibrary() }
    }

    private func rebuildLibrary() {
        let start = ProcessInfo.processInfo.systemUptime
        defer { timings?.record(.refresh, since: start) }
        do {
            items = try JSONDecoder().decode([LibraryItem].self, from: Data(replica.fileRecords().utf8))
                .sorted { $0.fields.name.localizedStandardCompare($1.fields.name) == .orderedAscending }
            index = Dictionary(grouping: items.filter { $0.fields.trashed == nil }) {
                Self.key($0.fields.parent, $0.fields.name)
            }
            added.removeAll(keepingCapacity: importing)
        } catch { failure = words(error) }
    }

    func save(_ id: String, _ patch: [String: Any]) {
        do { _ = try write(id, patch) }
        catch { failure = words(error) }
    }

    func deleteBinned(_ item: LibraryItem) {
        do {
            try replica.deleteBinnedFile(id: item.id, now: now())
            flush()
        } catch { failure = words(error) }
    }

    func emptyBin() {
        do {
            try replica.emptyFileBin(now: now())
            flush()
        } catch { failure = words(error) }
    }

    private func write(_ id: String, _ patch: [String: Any]) throws -> String {
        let bytes = try JSONSerialization.data(withJSONObject: patch)
        let saved = try replica.saveFile(id: id, patch: String(decoding: bytes, as: UTF8.self), now: now())
        // Track new destinations immediately without repeatedly sorting and
        // decoding the entire account. Batch folder writes and sync scheduling.
        if importing, id.isEmpty, let parent = patch["parent"] as? String, let name = patch["name"] as? String {
            added[Self.key(parent, name)] = patch["folder"] as? Bool == true ? .folder(saved) : .conflict
            unstored += 1
            if unstored >= 50, patch["folder"] as? Bool == true { flush() }
        } else {
            flush()
        }
        return saved
    }

    private func flush() {
        unstored = 0
        stored()
    }

    /// The core's own rules for a name, checked before any chunk is sent.
    private func checkName(_ name: String) throws {
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || name == "." || name == ".."
            || name.utf8.count > 255 || name.contains(where: { $0 == "/" || $0 == "\\" || $0 == "\0" }) {
            throw FolderImport.Skip("unsupported name")
        }
    }

    private func transfer(_ hash: String, body: Data? = nil) async throws -> Data {
        guard hash.count == 64, hash.allSatisfy({ $0.isHexDigit }),
              let url = credentialURL(info.server + "/v1/objects/" + hash),
              Keychain.load()?.token == info.token else { throw URLError(.userAuthenticationRequired) }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData)
        request.httpMethod = body == nil ? "GET" : "POST"
        request.httpBody = body
        request.setValue("Bearer " + info.token, forHTTPHeaderField: "Authorization")
        for attempt in 0...3 {
            guard Keychain.load()?.token == info.token else { throw URLError(.userAuthenticationRequired) }
            do {
                try Task.checkCancellation()
                let (data, response): (Data, URLResponse)
                if importing, let body, ImportExecution.shared.needsBackgroundTransfer,
                   let answer = try await BackgroundChunk.shared.upload(body, request: request, server: info.server) {
                    (data, response) = (Data(), answer)
                } else {
                    (data, response) = try await credentialData(for: request)
                }
                guard let http = response as? HTTPURLResponse, Keychain.load()?.token == info.token else {
                    throw URLError(.badServerResponse)
                }
                if (200..<300).contains(http.statusCode) { return data }
                guard [408, 429, 500, 502, 503, 504].contains(http.statusCode), attempt < 3 else {
                    throw URLError(.badServerResponse)
                }
            } catch let error as URLError {
                guard attempt < 3, [.timedOut, .networkConnectionLost, .notConnectedToInternet,
                                    .cannotConnectToHost].contains(error.code) else { throw error }
            }
            try await Task.sleep(nanoseconds: 500_000_000 << attempt)
        }
        throw URLError(.badServerResponse)
    }

    func upload(_ urls: [URL], parent: String) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            for url in urls {
                progress = 0
                try await uploadFile(url, parent: parent)
                if failure != nil { return }
            }
        } catch { failure = words(error) }
    }

    // All waiters share the same durable save and its error. Clear the task
    // before resuming any waiter so a later digest always gets a fresh save.
    private func commitImport() async throws {
        if let commit { return try await commit.value }
        let task = Task { @MainActor in
            defer { self.commit = nil }
            try await Task.sleep(nanoseconds: 2_000_000)
            let start = ProcessInfo.processInfo.systemUptime
            defer { self.timings?.record(.store, since: start) }
            try self.storeOrThrow()
        }
        commit = task
        try await task.value
    }

    private func uploadFile(_ url: URL, parent: String, ahead: URL? = nil,
                            onProgress: (@MainActor (Double) -> Void)? = nil) async throws {
        let importing = onProgress != nil
        try checkName(url.lastPathComponent)
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        if !importing { progress = 0 }
        let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        // The chunks are sent before there is a file to name them. One that
        // is sent is written down first, and stored: chunks that end up
        // with no file (the server is full, the connection drops, the name
        // was taken meanwhile, the app is closed) are on the server all the
        // same, and it is asked to remove them. The core keeps what is
        // stored for a chunk small, however large the file.
        let sending = try replica.beginUpload()
        var kept = false
        defer {
            if !kept {
                replica.endUpload(upload: sending, kept: false)
                storeQuietly()
                removeDeleted()
            }
        }
        let manifest = try await uploadEncryptedFile(url, mime: mime, ahead: ahead, timings: timings, send: { hash, sealed in
            try self.replica.uploadSends(upload: sending, chunk: hash)
            // Not sent unless that is stored: a chunk the server took and
            // this device has no record of could never be asked to be removed.
            do {
                if importing { try await self.commitImport() }
                else { try self.storeOrThrow() }
            } catch {
                throw NotStored(reason: words(error))
            }
            try Task.checkCancellation()
            let start = ProcessInfo.processInfo.systemUptime
            defer { self.timings?.record(.upload, since: start) }
            _ = try await self.transfer(hash, body: sealed)
        }, progress: { fraction in
            if let onProgress { onProgress(fraction) }
            else { self.report(fraction) }
        })
        try Task.checkCancellation()
        // A sync may have added a sibling while the chunks were in flight.
        if importing {
            guard case .missing = destination(parent, url.lastPathComponent) else {
                throw FolderImport.Skip("name already exists")
            }
        }
        let data = try JSONSerialization.jsonObject(with: Data(manifest.utf8))
        _ = try write("", ["folder": false, "parent": parent, "name": url.lastPathComponent, "data": data])
        replica.endUpload(upload: sending, kept: true)
        kept = true
        if importing {
            if unstored >= 50 { flush() }
            try await commitImport()
        } else {
            storeQuietly()
        }
    }

    private func destination(_ parent: String, _ name: String) -> FolderImport.Destination {
        if let created = added[Self.key(parent, name)] { return created }
        let matches = index[Self.key(parent, name)] ?? []
        guard let first = matches.first else { return .missing }
        return matches.count == 1 && first.fields.folder ? .folder(first.id) : .conflict
    }

    func restoreImport() {
        guard !checkedImport, !busy, !fetching, UIApplication.shared.applicationState == .active,
              Keychain.load()?.token == info.token else { return }
        checkedImport = true
        do {
            guard let saved = try SavedImport.load(info) else { return }
            let root = try saved.resolve()
            savedImport = saved
            retrySource = (root, saved.parent)
            importPaused = true
            if !saved.paused {
                Task { [weak self] in await self?.retryImport() }
            }
        } catch {
            SavedImport.clear()
            failure = "Could not reopen the import. Select the original folder again."
        }
    }

    func importFolder(_ root: URL, parent: String) async {
        guard !busy else { return }
        // Until the first sync is through, what the account already holds is unknown.
        guard !fetching else {
            failure = "Wait for the first sync to finish, then import the folder."
            return
        }
        guard Keychain.load()?.token == info.token else { return }
        guard parent.isEmpty || items.contains(where: { $0.id == parent && $0.fields.folder && $0.fields.trashed == nil }) else {
            failure = "The destination folder is unavailable."
            return
        }
        checkedImport = true
        busy = true
        retrySource = (root, parent)
        importPaused = false
        folderProgress = nil
        let scoped = root.startAccessingSecurityScopedResource()
        defer { if scoped { root.stopAccessingSecurityScopedResource() } }
        do {
            let saved = try SavedImport(root: root, parent: parent)
            try saved.save(info)
            savedImport = saved
        } catch {
            SavedImport.clear()
            savedImport = nil
            say("Keep myfiles open. This folder cannot be reopened automatically.")
        }
        let metrics = ImportTimings()
        timings = metrics
        defer {
            timings = nil
            Logger(subsystem: "xyz.matasci.myfiles", category: "Import").info("\(metrics.summary, privacy: .public)")
        }
        ImportExecution.shared.begin { [weak self] in self?.pauseImport() }
        let task = Task {
            let width = await FolderImport.parallelism(server: self.info.server)
            await FolderImport.run(root: root, parent: parent, parallelism: width, timings: metrics,
                                   lookup: self.destination, createFolder: { parent, name in
                try self.checkName(name)
                return try self.write("", ["folder": true, "parent": parent, "name": name])
            }, upload: { url, parent, ahead, report in
                try await self.uploadFile(url, parent: parent, ahead: ahead, onProgress: report)
            }, describe: words, update: { state in
                guard self.retrySource != nil else { return }
                self.folderProgress = state
                ImportExecution.shared.update(state)
            })
            self.flush()
            // The chunks alone cannot be opened on another device. Keep
            // the import cancellable until its records have been sent.
            if !Task.isCancelled, self.unsent > 0 {
                let start = ProcessInfo.processInfo.systemUptime
                await self.syncUntilCaughtUp()
                metrics.record(.finalSync, since: start)
            }
        }
        importTask = task
        await task.value
        importTask = nil
        rebuildLibrary()
        var success = false
        defer {
            ImportExecution.shared.finish(success: success)
            busy = false
        }
        guard !task.isCancelled else { return }
        do {
            try storeOrThrow()
            if unsent > 0 {
                failure = "Changes are saved on this device and still need to sync."
                importPaused = true
            }
            success = unsent == 0 && folderProgress?.failed.isEmpty == true
            if success {
                SavedImport.clear()
                savedImport = nil
                retrySource = nil
            } else {
                preserveForRetry()
            }
        } catch {
            failure = words(error)
            importPaused = true
        }
    }

    private func preserveForRetry() {
        savedImport?.paused = true
        do { try savedImport?.save(info) }
        catch {
            SavedImport.clear()
            failure = "Select the folder again after restarting myfiles."
        }
    }

    func pauseImport() {
        guard importing else { return }
        importPaused = true
        preserveForRetry()
        importTask?.cancel()
    }

    func cancelImport() {
        importTask?.cancel()
        dismissImport()
    }

    func retryImport() async {
        if !busy, let (root, parent) = retrySource { await importFolder(root, parent: parent) }
    }

    func dismissImport() {
        savedImport = nil
        SavedImport.clear()
        importPaused = false
        retrySource = nil
        folderProgress = nil
    }

    @discardableResult
    func download(_ item: LibraryItem, to folder: URL, forPreview: Bool = false) async throws -> URL {
        guard !busy, let data = item.fields.data else { throw URLError(.cannotDecodeContentData) }
        let name = item.fields.name
        guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\0") else {
            throw URLError(.badURL)
        }
        progress = 0
        busy = true
        let scoped = folder.startAccessingSecurityScopedResource()
        defer {
            busy = false
            if scoped { folder.stopAccessingSecurityScopedResource() }
        }
        let destination = folder.appendingPathComponent(name)
        guard !FileManager.default.fileExists(atPath: destination.path) else {
            throw CocoaError(.fileWriteFileExists)
        }
        let manifest = try replica.fileManifest(id: item.id, key: data.key)
        let reader = try FileDownload(manifest: manifest)
        let chunks = try JSONDecoder().decode(LibraryItem.Manifest.self, from: Data(manifest.utf8)).chunks
        // Stage beside the destination so finishing needs no second full-size copy.
        // A terminated download cannot clean up; clear what earlier ones left here.
        for stale in (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        where stale.lastPathComponent.hasPrefix(".mysync-") && stale.lastPathComponent.hasSuffix(".partial") {
            try? FileManager.default.removeItem(at: stale)
        }
        let partial = folder.appendingPathComponent(".mysync-\(UUID().uuidString).partial")
        try Data().write(to: partial, options: forPreview ? [.withoutOverwriting, .completeFileProtection] : .withoutOverwriting)
        defer { try? FileManager.default.removeItem(at: partial) }
        let file = try FileHandle(forWritingTo: partial)
        defer { try? file.close() }
        for (index, hash) in chunks.enumerated() {
            try Task.checkCancellation()
            let sealed = try await transfer(hash)
            try await Task.detached {
                let bytes = try reader.read(index: UInt32(index), bytes: sealed)
                try file.write(contentsOf: bytes)
            }.value
            report(Double(index + 1) / Double(chunks.count))
        }
        guard try file.offset() == UInt64(data.size) else { throw URLError(.cannotDecodeContentData) }
        try file.close()
        try Task.checkCancellation()
        try FileManager.default.moveItem(at: partial, to: destination)
        return destination
    }
}
