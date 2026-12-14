import Combine
import Foundation
import MysyncCore

/// The logins on this device: what the core knows about logins, on top of
/// the replica and the sync both apps share (SyncedModel). The web vault's
/// counterpart is app-web/src/vault/vault.js.
@MainActor
final class VaultModel: SyncedModel {
    override var app: SyncedApp { .vault }

    /// Every login that is not in the bin, by name.
    @Published private(set) var logins: [Login] = []
    /// The logins in the bin, the most recently binned first.
    @Published private(set) var bin: [Login] = []

    /// What looking through the logins finds; which reports there are and
    /// what they say is the core's.
    @Published private(set) var reports: [LoginReport] = []

    func login(_ id: String) -> Login? {
        replica.login(id: id)
    }

    /// The logins that fit what was typed; what fits is the core's to say.
    func find(_ text: String) -> [Login] {
        replica.findLogins(text: text)
    }

    /// Stores what was filled in: a new login without an id, otherwise that
    /// login changed. Throws what the core refuses, in words.
    func save(_ id: String?, _ typed: TypedLogin) throws -> String {
        let saved = try replica.saveLogin(id: id, typed: typed, now: now())
        stored()
        return saved
    }

    /// Deleting: the login goes to the bin and stays there.
    func trash(_ id: String) {
        change { try replica.trashLogin(id: id, now: now()) }
    }

    func restore(_ id: String) {
        change { try replica.restoreLogin(id: id, now: now()) }
    }

    /// The only thing that deletes for good.
    func emptyBin() {
        change { _ = try replica.emptyLoginBin(now: now()) }
    }

    /// Every version of a login the server has, newest first.
    func history(_ id: String) async throws -> [LoginVersion] {
        let (replica, session) = (replica, session)
        // Opening each version is work: not for the main thread.
        return try await Task.detached {
            let answer = try await sendHistory(session, id: id)
            return try session.loginHistory(replica: replica, id: id, response: answer)
        }.value
    }

    /// Makes the login what it was in an earlier version. That is one more
    /// change: the versions in between stay in the history.
    func revert(_ id: String, to version: Login) {
        change { try replica.revertLogin(id: id, version: version, now: now()) }
    }

    /// What importing a file the core has read would do, in words.
    func importSummary(_ file: LoginFile) -> ImportSummary {
        replica.loginImportSummary(file: file)
    }

    /// Brings in the file's logins that are not here yet; says how many.
    func importLogins(_ file: LoginFile) -> UInt32 {
        var count: UInt32 = 0
        change { count = try replica.importLogins(file: file, now: now()) }
        return count
    }

    /// Every login that is not in the bin, as a file other password managers
    /// read. Nothing in it is encrypted.
    func exportCsv() -> Data {
        Data(replica.exportLoginsCsv().utf8)
    }

    override func refresh() {
        super.refresh()
        logins = replica.logins()
        bin = replica.loginBin()
        reports = replica.loginReports()
        // What the keyboard suggests follows every change and every sync.
        AutoFillSuggestions.offer(logins, passkeys: replica.passkeys())
    }

    /// Only what touched a login is this app's to say; the notes app says the rest.
    override func synced(_ outcome: SyncOutcome) {
        if !outcome.loginNotice.isEmpty { notice = outcome.loginNotice }
    }
}
