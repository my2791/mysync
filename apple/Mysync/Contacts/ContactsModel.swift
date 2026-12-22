import Combine
import Foundation
import MysyncCore

/// The contacts on this device: what the core knows about contacts, on top
/// of the replica and the sync every app shares (SyncedModel). The web
/// app's counterpart is app-web/src/contacts/contacts.js.
@MainActor
final class ContactsModel: SyncedModel {
    override var app: SyncedApp { .contacts }

    /// Every contact that is not in the bin, by name.
    @Published private(set) var contacts: [Contact] = []
    /// The contacts in the bin, the most recently binned first.
    @Published private(set) var bin: [Contact] = []

    func contact(_ id: String) -> Contact? {
        replica.contact(id: id)
    }

    /// The contacts that fit what was typed; what fits is the core's to say.
    func find(_ text: String) -> [Contact] {
        replica.findContacts(text: text)
    }

    /// Stores what was filled in: a new contact without an id, otherwise
    /// that contact changed. Throws what the core refuses, in words.
    func save(_ id: String?, _ typed: TypedContact) throws -> String {
        let saved = try replica.saveContact(id: id, typed: typed, now: now())
        stored()
        return saved
    }

    /// Says that a contact is the user's own card, or no longer is. One at
    /// most is; it leads the list.
    func setMine(_ id: String, _ mine: Bool) {
        change { try replica.setMyContact(id: id, mine: mine, now: now()) }
    }

    /// Deleting: the contact goes to the bin and stays there.
    func trash(_ id: String) {
        change { try replica.trashContact(id: id, now: now()) }
    }

    func restore(_ id: String) {
        change { try replica.restoreContact(id: id, now: now()) }
    }

    /// The only thing that deletes for good.
    func emptyBin() {
        change { _ = try replica.emptyContactBin(now: now()) }
    }

    /// Every version of a contact the server has, newest first.
    func history(_ id: String) async throws -> [ContactVersion] {
        let (replica, session) = (replica, session)
        // Opening each version is work: not for the main thread.
        return try await Task.detached {
            let answer = try await sendHistory(session, id: id)
            return try session.contactHistory(replica: replica, id: id, response: answer)
        }.value
    }

    /// Makes the contact what it was in an earlier version. That is one more
    /// change: the versions in between stay in the history.
    func revert(_ id: String, to version: TypedContact) {
        change { try replica.revertContact(id: id, version: version, now: now()) }
    }

    /// What importing a file the core has read would do, in words.
    func importSummary(_ file: ContactFile) -> ImportSummary {
        replica.contactImportSummary(file: file)
    }

    /// Brings in the file's contacts that are not here yet; says how many.
    func importContacts(_ file: ContactFile) -> UInt32 {
        var count: UInt32 = 0
        change { count = try replica.importContacts(file: file, now: now()) }
        return count
    }

    /// Every contact that is not in the bin, as a vCard file other address
    /// books read. Nothing in it is encrypted.
    func exportVcf() -> Data {
        Data(replica.exportContactsVcf().utf8)
    }

    override func refresh() {
        super.refresh()
        let now = replica.contacts()
        // Every change is on disk by the time the screens are told of it,
        // so the iPhone's own Contacts app can be told as well.
        if now != contacts { SystemContacts.changed() }
        contacts = now
        bin = replica.contactBin()
    }

    /// Only what touched a contact is this app's to say.
    override func synced(_ outcome: SyncOutcome) {
        if !outcome.contactNotice.isEmpty { notice = outcome.contactNotice }
    }
}

/// "1 contact", "3 contacts".
func howManyContacts(_ count: some BinaryInteger) -> String {
    "\(count) contact\(count == 1 ? "" : "s")"
}

/// A birthday as it is read: "10 December 1815", or "10 December" when the
/// year is not known. The core writes it `1815-12-10` or `--12-10`.
func birthdayText(_ day: String) -> String {
    let parts = day.hasPrefix("--") ? ["", String(day.dropFirst(2).prefix(2)), String(day.suffix(2))] : day.split(separator: "-").map(String.init)
    guard parts.count == 3, let month = Int(parts[1]), let date = Int(parts[2]), (1...12).contains(month) else { return day }
    // A calendar made from its identifier has no locale, and names its months "M12".
    var calendar = Calendar(identifier: .gregorian)
    calendar.locale = .current
    let name = calendar.monthSymbols[month - 1]
    return parts[0].isEmpty ? "\(date) \(name)" : "\(date) \(name) \(Int(parts[0]) ?? 0)"
}

/// An address on its lines, the way it goes on an envelope.
func addressLines(_ address: ContactAddress) -> String {
    let town = [address.postcode, address.city].filter { !$0.isEmpty }.joined(separator: " ")
    return [address.street, town, address.region, address.country].filter { !$0.isEmpty }.joined(separator: "\n")
}
