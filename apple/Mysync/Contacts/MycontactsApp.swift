import MysyncCore
import SwiftUI

@main
struct MycontactsApp: App {
    @StateObject private var app = ContactsApp.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let contacts = app.contacts {
                    ContactListView(contacts: contacts, signOut: app.signOut)
                        .modifier(AccountTheme(model: contacts))
                        .transition(.opacity)
                } else {
                    SignInView(
                        systemImage: "person.crop.circle", name: "mycontacts", tagline: "Your contacts, encrypted on this device.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                        .transition(.opacity)
                }
            }
            .animation(.easeInOut(duration: 0.25), value: app.contacts == nil)
            .tint(.mysync)
        }
        // Sync when the app comes to the front, and for as long as it stays there.
        .onChange(of: phase) { phase in
            if phase == .active {
                app.cameToFront()
                app.contacts?.start()
            } else if phase == .background {
                app.contacts?.leave()
            } else {
                app.contacts?.stop()
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await ContactsApp.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, if any. The session is the
/// one the other mysync apps use, kept in the Keychain they all share.
@MainActor
final class ContactsApp: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = ContactsApp()

    @Published private(set) var contacts: ContactsModel?
    /// Why the contacts of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""

    init() {
        guard let info = Keychain.load() else { return }
        (server, username) = (info.server, info.username)
        // The session ended on the server; the contacts are still here.
        if info.token.isEmpty { return }
        do {
            try open(info)
        } catch {
            // Nothing is removed: signing in again opens the same contacts.
            problem = "The contacts on this device could not be opened (\(words(error)))."
        }
    }

    /// Remembers the session and opens the contacts stored for its account.
    func signedIn(_ info: SessionInfo) throws {
        try Keychain.save(info)
        try open(info)
        problem = ""
    }

    /// This app's contacts leave the device, unsent changes included: the screen
    /// asks first when there are any. The other apps find the session gone
    /// when they are next opened; their records stay, unreadable without the key.
    func signOut() {
        guard let contacts else { return }
        (server, username) = (contacts.info.server, contacts.info.username)
        contacts.signOut()
        Keychain.clear()
        // The iPhone's own Contacts app lets go of them too.
        SystemContacts.changed()
        problem = ""
        self.contacts = nil
    }

    /// The other apps share the session: one may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        let kept = Keychain.load()
        if let contacts {
            if let kept, kept.token == contacts.info.token, kept.username == contacts.info.username, kept.server == contacts.info.server { return }
            // Signed out over there, or signed in anew. The contacts stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            contacts.stop()
            (server, username) = (contacts.info.server, contacts.info.username)
            problem = "Please sign in again."
            self.contacts = nil
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil { problem = "" }
    }

    /// iOS woke the app while it is out of sight: one sync. What it changed
    /// the iPhone's own Contacts app is told before the moment is over.
    func refreshInBackground() async {
        let before = contacts?.contacts
        await BackgroundSync.run(contacts)
        if let now = contacts?.contacts, now != before { await SystemContacts.lookAgain() }
    }

    private func open(_ info: SessionInfo) throws {
        // Where the Contact Provider extension can read them too.
        let contacts = try ContactsModel(info: info, folder: SharedFolder.url)
        contacts.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        contacts.start()
        self.contacts = contacts
    }

    /// The server no longer knows the session. The contacts stay on this device,
    /// unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        // An answer that comes late, after signing in anew here or in
        // another app, ends nothing: that sign-in is another one.
        guard contacts?.info.token == info.token else { return }
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        contacts = nil
    }
}
