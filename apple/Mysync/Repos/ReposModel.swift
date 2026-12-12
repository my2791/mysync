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
/// of the repositories. The repositories are not kept: they are asked of
/// the providers, straight from this device, with the requests the core
/// writes. The web app's counterpart is app-web/src/repos.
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

    func account(_ id: String) -> RepoAccount? {
        accounts.first { $0.id == id }
    }

    /// A provider is being asked.
    var reading: Bool { loads.values.contains { $0.reading } }

    /// When the oldest of what is shown was read.
    var readAt: Date? { accounts.compactMap { loads[$0.id]?.at }.min() }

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

    /// Asks the providers again: every account, or only `ids`.
    func read(_ ids: [String]? = nil) {
        for id in ids ?? accounts.map(\.id) {
            runs += 1
            let run = runs
            var load = loads[id] ?? RepoLoad()
            load.reading = true
            load.run = run
            loads[id] = load
            let replica = replica
            Task { [weak self] in
                let result = await ReposModel.fetch(replica, id)
                // Asked again meanwhile, or the account is gone: this answer is old.
                guard let self, var load = self.loads[id], load.run == run else { return }
                load.reading = false
                switch result {
                case let .success(read):
                    load.repos = read.repos
                    load.login = read.login
                    load.cut = read.cut
                    load.problem = ""
                    load.at = Date()
                case let .failure(error):
                    load.problem = words(error)
                }
                self.loads[id] = load
                self.compare()
            }
        }
    }

    /// Asks again what was read more than a while ago.
    func readIfOld() {
        let old = accounts.map(\.id).filter { id in
            guard let load = loads[id], !load.reading else { return false }
            return Date().timeIntervalSince(load.at ?? .distantPast) > Self.stale
        }
        if !old.isEmpty { read(old) }
    }

    /// All of an account's repositories, a page at a time.
    private nonisolated static func fetch(_ replica: Replica, _ id: String) async -> Result<Read, Error> {
        var read = Read()
        var after: String?
        do {
            for _ in 0..<repoPages {
                let request = try replica.reposRequest(id: id, after: after)
                let answer = await send(request)
                let page = try replica.reposPage(id: id, response: answer)
                read.repos += page.repos
                if !page.login.isEmpty { read.login = page.login }
                guard let next = page.next else { return .success(read) }
                after = next
            }
            read.cut = true
            return .success(read)
        } catch {
            return .failure(error)
        }
    }

    /// Puts the copies side by side: only the accounts that have answered,
    /// so that nothing is said to be missing from one that could not be read.
    private func compare() {
        let loaded = accounts.compactMap { account in
            loads[account.id]?.repos.map { LoadedRepos(account: account.id, repos: $0) }
        }
        rows = replica.repoOverview(loaded: loaded)
    }

    /// Follows what a sync or an edit did to the accounts: new ones are
    /// read, gone ones forgotten.
    override func refresh() {
        super.refresh()
        accounts = replica.repoAccounts()
        for id in loads.keys where account(id) == nil { loads[id] = nil }
        let fresh = accounts.map(\.id).filter { loads[$0] == nil }
        if !fresh.isEmpty { read(fresh) }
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
