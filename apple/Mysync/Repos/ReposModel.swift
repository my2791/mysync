import Combine
import Foundation
import MysyncCore

/// What to show of the repositories.
enum RepoFilter: String, CaseIterable, Hashable {
    case all, behind, missing, same, failing, requests

    var name: String {
        switch self {
        case .all: "All repositories"
        case .behind: "Out of date"
        case .missing: "Missing a copy"
        case .same: "Up to date"
        case .failing: "Checks failing"
        case .requests: "With open requests"
        }
    }

    var systemImage: String {
        switch self {
        case .all: "square.stack.3d.up"
        case .behind: "clock.arrow.circlepath"
        case .missing: "questionmark.folder"
        case .same: "checkmark.circle"
        case .failing: "xmark.octagon"
        case .requests: "arrow.triangle.pull"
        }
    }

    func takes(_ row: RepoRow) -> Bool {
        switch self {
        case .all: true
        case .behind: row.behind
        case .missing: !row.missing.isEmpty
        case .same: row.state == "same"
        case .failing: row.copies.contains { $0.repo.ci == "failed" }
        case .requests: row.copies.contains { $0.repo.requests > 0 }
        }
    }
}

/// 50 repositories come at a time; an account with more than this many
/// pages has the rest left out, and the screen says so.
private let repoPages = 40

/// All that a provider said of an account, its pages put together.
private struct Read {
    var login = ""
    var repos: [Repo] = []
    var cut = false
}

/// What an account's provider said when it was last asked.
struct RepoLoad: Equatable {
    /// It is being asked right now.
    var reading = false
    /// Its repositories; nil until it has answered once. An account that
    /// fails keeps the ones it showed before.
    var repos: [Repo]?
    /// `repos` are only those read so far: it is being read for the first time.
    var partial = false
    /// Whose token it is, as the provider knows them.
    var login = ""
    /// There are more repositories than were read.
    var cut = false
    /// Why it could not be read, in words; empty when it could.
    var problem = ""
    var at: Date?
    /// Which asking this is the answer to: a later one makes it old.
    var run = 0
}

/// The accounts with GitHub and GitLab on this device, on top of the replica
/// and the sync the apps share (SyncedModel), and what their providers say
/// of the repositories. The repositories are not synced: they are asked of
/// the providers, straight from this device, with the requests the core
/// writes, and what they last said is kept here, sealed, so that the app
/// opens with it at once. The web app's counterpart is app-web/src/repos.
@MainActor
final class ReposModel: SyncedModel {
    override var app: SyncedApp { .repos }

    /// What was read is asked again when the app comes back after this long.
    private static let stale: TimeInterval = 10 * 60

    /// The accounts, by name; never with their tokens.
    @Published private(set) var accounts: [RepoAccount] = []
    /// What each account's provider said, by the account's id.
    @Published private(set) var loads: [String: RepoLoad] = [:]
    /// Every repository of the accounts that were read, by name, with how
    /// its copies compare.
    @Published private(set) var rows: [RepoRow] = []
    private var runs = 0
    /// What was kept from the last run has been taken in.
    private var opened = false

    func account(_ id: String) -> RepoAccount? {
        accounts.first { $0.id == id }
    }

    /// A provider is being asked.
    var reading: Bool { loads.values.contains { $0.reading } }

    /// When the oldest of what is shown was read.
    var readAt: Date? { accounts.compactMap { loads[$0.id]?.partial == true ? nil : loads[$0.id]?.at }.min() }

    func count(_ filter: RepoFilter) -> Int {
        rows.filter(filter.takes).count
    }

    /// Stores what was filled in: a new account without an id, otherwise
    /// that account changed. Throws what the core refuses, in words.
    @discardableResult
    func save(_ id: String?, _ typed: TypedRepoAccount) throws -> String {
        let saved = try replica.saveRepoAccount(id: id, typed: typed, now: now())
        // A new account is read as soon as it is seen; one that changed is read again.
        stored()
        if id != nil { read([saved]) }
        return saved
    }

    /// Removes an account, and its token with it, from every device.
    func delete(_ id: String) {
        change { try replica.deleteRepoAccount(id: id, now: now()) }
    }

    /// Asks the providers again: every account, or only `ids`. An account
    /// read for the first time shows its repositories as they come; one
    /// that shows some already keeps them until all the new ones are here.
    func read(_ ids: [String]? = nil) {
        for id in ids ?? accounts.map(\.id) {
            runs += 1
            let run = runs
            var load = loads[id] ?? RepoLoad()
            let first = load.repos == nil || load.partial
            load.reading = true
            load.run = run
            loads[id] = load
            let replica = replica
            Task { [weak self] in
                var read = Read()
                var after: String?
                do {
                    for _ in 0..<repoPages {
                        let page = try await ReposModel.page(replica, id, after)
                        read.repos += page.repos
                        if !page.login.isEmpty { read.login = page.login }
                        guard let next = page.next else {
                            self?.finish(id, run, .success(read))
                            return
                        }
                        after = next
                        if first { self?.some(id, run, read.repos) }
                    }
                    read.cut = true
                    self?.finish(id, run, .success(read))
                } catch {
                    self?.finish(id, run, .failure(error))
                }
            }
        }
    }

    /// Some of an account's repositories have come, and more are on their way.
    private func some(_ id: String, _ run: Int, _ repos: [Repo]) {
        guard var load = loads[id], load.run == run else { return }
        load.repos = repos
        load.partial = true
        loads[id] = load
        compare()
    }

    /// An account's provider has answered in full, or failed.
    private func finish(_ id: String, _ run: Int, _ result: Result<Read, Error>) {
        // Asked again meanwhile, or the account is gone: this answer is old.
        guard var load = loads[id], load.run == run else { return }
        load.reading = false
        switch result {
        case let .success(read):
            load.repos = read.repos
            load.partial = false
            load.login = read.login
            load.cut = read.cut
            load.problem = ""
            load.at = Date()
        case let .failure(error):
            load.problem = words(error)
        }
        loads[id] = load
        if load.problem.isEmpty { keep() }
        compare()
    }

    /// Asks again what was read more than a while ago.
    func readIfOld() {
        let old = accounts.map(\.id).filter { id in
            guard let load = loads[id], !load.reading else { return false }
            return Date().timeIntervalSince(load.at ?? .distantPast) > Self.stale
        }
        if !old.isEmpty { read(old) }
    }

    /// One page of an account's repositories.
    private nonisolated static func page(_ replica: Replica, _ id: String, _ after: String?) async throws -> RepoPage {
        let request = try replica.reposRequest(id: id, after: after)
        let answer = await send(request)
        return try replica.reposPage(id: id, response: answer)
    }

    /// Where what the providers last said is kept between runs, sealed by
    /// the core with the account's key: it names private repositories.
    private static let cacheKey = "repos.cache"

    /// Keeps what was read in full for the next time the app is opened.
    private func keep() {
        let cached = loads.compactMap { id, load -> CachedRepos? in
            guard let repos = load.repos, !load.partial else { return nil }
            let at = Int64((load.at ?? .distantPast).timeIntervalSince1970 * 1000)
            return CachedRepos(account: id, login: load.login, at: max(at, 0), cut: load.cut, repos: repos)
        }
        if let sealed = try? replica.sealRepoCache(cached: cached) {
            UserDefaults.standard.set(sealed, forKey: Self.cacheKey)
        }
    }

    /// Takes in what was read the last time the app was open, so that the
    /// list is there at once. Nothing after signing in to another account.
    private func openKept() {
        guard let sealed = UserDefaults.standard.string(forKey: Self.cacheKey) else { return }
        for cached in replica.openRepoCache(sealed: sealed) where loads[cached.account] == nil {
            loads[cached.account] = RepoLoad(
                repos: cached.repos, login: cached.login, cut: cached.cut,
                at: Date(timeIntervalSince1970: Double(cached.at) / 1000)
            )
        }
    }

    /// Signing out takes what was kept of the repositories with it.
    override func signOut() {
        UserDefaults.standard.removeObject(forKey: Self.cacheKey)
        super.signOut()
    }

    /// Puts the copies side by side: only the accounts that have answered,
    /// so that nothing is said to be missing from one that could not be read.
    private func compare() {
        let loaded = accounts.compactMap { account in
            loads[account.id].flatMap { load in load.repos.map { LoadedRepos(account: account.id, repos: $0, partial: load.partial) } }
        }
        rows = replica.repoOverview(loaded: loaded)
    }

    /// Follows what a sync or an edit did to the accounts: new ones are
    /// read, gone ones forgotten.
    override func refresh() {
        super.refresh()
        accounts = replica.repoAccounts()
        let opening = !opened
        if opening {
            opened = true
            openKept()
        }
        let gone = loads.keys.filter { account($0) == nil }
        for id in gone { loads[id] = nil }
        if !gone.isEmpty { keep() }
        let fresh = accounts.map(\.id).filter { loads[$0] == nil }
        if !fresh.isEmpty { read(fresh) }
        // What was kept from a while ago is asked again.
        if opening { readIfOld() }
        compare()
    }

    /// An account another device changed is read again; only what touched
    /// an account is this app's to say.
    override func synced(_ outcome: SyncOutcome) {
        let changed = outcome.changed.filter { account($0) != nil }
        if !changed.isEmpty { read(changed) }
        if outcome.conflicts.contains(where: { account($0.copyId) != nil }) {
            notice = "An account was changed on two devices at once. Both versions were kept; remove the one that is not right."
        }
    }
}

/// "1 repository", "3 repositories".
func howManyRepos(_ count: some BinaryInteger) -> String {
    "\(count) \(count == 1 ? "repository" : "repositories")"
}

/// What the core says, as a sentence.
func sentence(_ error: Error) -> String {
    let text = words(error)
    return text.hasSuffix(".") ? text : text.prefix(1).uppercased() + text.dropFirst() + "."
}
