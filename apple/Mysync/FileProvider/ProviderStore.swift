import FileProvider
import MysyncCore

/// One in-memory replica per extension instance. Never open the app's SQLite
/// database from a second writer. Only reuse a fully acknowledged snapshot.
final class ProviderStore {
    let domain: NSFileProviderDomain
    private let lock = NSLock()
    private var tail: Task<Void, Never>?
    private var invalidated = false
    private var cached: (token: String, replica: Replica)?
    /// Only touched inside `run`.
    var histories = [NSFileProviderItemIdentifier: ListingHistory]()

    init(_ domain: NSFileProviderDomain) {
        self.domain = domain
        let url = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("working-set-" + domain.identifier.rawValue + ".plist")
        histories[.workingSet] = ListingHistory(url: url)
    }

    func invalidate() {
        lock.lock()
        invalidated = true
        cached = nil
        lock.unlock()
    }

    private func authorize() throws -> SessionInfo {
        lock.lock()
        defer { lock.unlock() }
        guard !invalidated else { throw CancellationError() }
        do {
            return try FilesDomain.session(for: domain.identifier)
        } catch {
            cached = nil
            throw error
        }
    }

    private func takeReplica(_ info: SessionInfo) throws -> Replica {
        lock.lock()
        defer {
            cached = nil
            lock.unlock()
        }
        if let cached, cached.token == info.token { return cached.replica }
        return try Replica(masterKey: info.masterKey, records: [])
    }

    private func remember(_ transaction: Transaction) {
        lock.lock()
        defer { lock.unlock() }
        if !invalidated { cached = (transaction.info.token, transaction.replica) }
    }

    // File Provider can issue overlapping callbacks. Serialize across awaits,
    // including the preflight name check, upload and final acknowledgement.
    @discardableResult
    func run<T>(_ work: @escaping (Transaction, FileTree) async throws -> T,
                completion: @escaping (Result<T, Error>) -> Void) -> Progress {
        let progress = Progress(totalUnitCount: 1)
        lock.lock()
        let previous = tail
        let task = Task {
            await previous?.value
            do {
                let info = try authorize()
                let transaction = Transaction(info: info, replica: try takeReplica(info)) { [self] in
                    let current = try authorize()
                    guard current.token == info.token else { throw NSFileProviderError(.notAuthenticated) }
                    return current
                }
                let tree = try await transaction.sync()
                let value = try await work(transaction, tree)
                _ = try transaction.authorize()
                remember(transaction)
                progress.completedUnitCount = 1
                completion(.success(value))
            } catch {
                completion(.failure(providerError(error)))
            }
        }
        tail = task
        lock.unlock()
        progress.cancellationHandler = { task.cancel() }
        return progress
    }
}

private func providerError(_ error: Error) -> Error {
    if case TransferFailure.collision(let item) = error {
        return NSError.fileProviderErrorForCollision(with: ProviderItem(item))
    }
    if error is CancellationError { return CocoaError(.userCancelled) }
    if let url = error as? URLError {
        switch url.code {
        case .userAuthenticationRequired: return NSFileProviderError(.notAuthenticated)
        case .cancelled: return CocoaError(.userCancelled)
        case .notConnectedToInternet, .cannotFindHost, .cannotConnectToHost, .networkConnectionLost, .timedOut:
            return NSFileProviderError(.serverUnreachable)
        default: break
        }
    }
    let domain = (error as NSError).domain
    if domain == NSFileProviderErrorDomain || domain == NSCocoaErrorDomain { return error }
    return NSFileProviderError(.cannotSynchronize)
}
