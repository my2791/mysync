import MysyncCore
import SwiftUI

@main
struct MybooksApp: App {
    @StateObject private var app = BooksApp.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let books = app.books {
                    BookHomeView(books: books, signOut: app.signOut)
                        .modifier(AccountTheme(model: books))
                        .transition(.opacity)
                } else {
                    SignInView(
                        systemImage: "books.vertical", name: "mybooks", tagline: "Your books, encrypted on this device.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                        .transition(.opacity)
                }
            }
            .animation(.easeInOut(duration: 0.25), value: app.books == nil)
            .tint(.mysync)
        }
        // Sync when the app comes to the front, and for as long as it stays there.
        .onChange(of: phase) { phase in
            if phase == .active {
                app.cameToFront()
                app.books?.start()
            } else if phase == .background {
                app.books?.leave()
            } else {
                app.books?.stop()
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await BooksApp.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, if any. The session is the
/// one the other mysync apps use, kept in the Keychain they all share.
@MainActor
final class BooksApp: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = BooksApp()

    @Published private(set) var books: BooksModel?
    /// Why the books of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""

    init() {
        guard let info = Keychain.load() else { return }
        (server, username) = (info.server, info.username)
        // The session ended on the server; the books are still here.
        if info.token.isEmpty { return }
        do {
            try open(info)
        } catch {
            // Nothing is removed: signing in again opens the same books.
            problem = "The books on this device could not be opened (\(words(error)))."
        }
    }

    /// Remembers the session and opens the books stored for its account.
    func signedIn(_ info: SessionInfo) throws {
        try Keychain.save(info)
        try open(info)
        problem = ""
    }

    /// This app's books leave the device, unsent changes included: the screen
    /// asks first when there are any. The other apps find the session gone
    /// when they are next opened; their records stay, unreadable without the key.
    func signOut() {
        guard let books else { return }
        (server, username) = (books.info.server, books.info.username)
        books.signOut()
        Keychain.clear()
        problem = ""
        self.books = nil
    }

    /// The other apps share the session: one may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        let kept = Keychain.load()
        if let books {
            if let kept, kept.token == books.info.token, kept.username == books.info.username, kept.server == books.info.server { return }
            // Signed out over there, or signed in anew. The books stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            books.stop()
            (server, username) = (books.info.server, books.info.username)
            problem = "Please sign in again."
            self.books = nil
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil { problem = "" }
    }

    /// iOS woke the app while it is out of sight: one sync.
    func refreshInBackground() async {
        await BackgroundSync.run(books)
    }

    private func open(_ info: SessionInfo) throws {
        let books = try BooksModel(info: info)
        books.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        books.start()
        self.books = books
    }

    /// The server no longer knows the session. The books stay on this device,
    /// unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        // An answer that comes late, after signing in anew here or in
        // another app, ends nothing: that sign-in is another one.
        guard books?.info.token == info.token else { return }
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        books = nil
    }
}
