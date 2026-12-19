import MysyncCore
import SwiftUI

@main
struct MysyncApp: App {
    @StateObject private var app = AppModel.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let notes = app.notes {
                    NoteListView(notes: notes, signOut: app.signOut)
                        .modifier(AccountTheme(model: notes))
                        .transition(.opacity)
                } else {
                    SignInView(
                        systemImage: "lock.doc.fill", name: "mynotes", tagline: "Your notes, encrypted on this device.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                        .transition(.opacity)
                }
            }
            .animation(.easeInOut(duration: 0.25), value: app.notes == nil)
            .tint(.mysync)
        }
        // Sync when the app comes to the front, and for as long as it stays there.
        .onChange(of: phase) { phase in
            if phase == .active {
                app.cameToFront()
                app.notes?.start()
            } else if phase == .background {
                app.notes?.leave()
            } else {
                app.notes?.stop()
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await AppModel.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, if any.
@MainActor
final class AppModel: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = AppModel()

    @Published private(set) var notes: NotesModel?
    /// Why the notes of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""

    init() {
        guard let info = Keychain.load() else { return }
        (server, username) = (info.server, info.username)
        // The session ended on the server; the notes are still here.
        if info.token.isEmpty { return }
        do {
            try open(info)
        } catch {
            // Nothing is removed: signing in again opens the same notes.
            problem = "The notes on this device could not be opened (\(words(error)))."
        }
    }

    /// Remembers the session and opens the notes stored for its account.
    func signedIn(_ info: SessionInfo) throws {
        try Keychain.save(info)
        try open(info)
        problem = ""
    }

    /// This app's notes leave the device, unsent changes included: the screen
    /// asks first when there are any. The vault app finds the session gone
    /// when it is next opened; its records stay, unreadable without the key.
    func signOut() {
        guard let notes else { return }
        (server, username) = (notes.info.server, notes.info.username)
        notes.signOut()
        Keychain.clear()
        problem = ""
        self.notes = nil
    }

    /// The vault app shares the session: it may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        let kept = Keychain.load()
        if let notes {
            if let kept, kept.token == notes.info.token, kept.username == notes.info.username, kept.server == notes.info.server { return }
            // Signed out over there, or signed in anew. The notes stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            notes.stop()
            (server, username) = (notes.info.server, notes.info.username)
            problem = "Please sign in again."
            self.notes = nil
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil { problem = "" }
    }

    /// iOS woke the app while it is out of sight: one sync.
    func refreshInBackground() async {
        await BackgroundSync.run(notes)
    }

    private func open(_ info: SessionInfo) throws {
        let notes = try NotesModel(info: info)
        notes.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        notes.start()
        self.notes = notes
    }

    /// The server no longer knows the session. The notes stay on this device,
    /// unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        // An answer that comes late, after signing in anew here or in the
        // other app, ends nothing: that sign-in is another one.
        guard notes?.info.token == info.token else { return }
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        notes = nil
    }
}
