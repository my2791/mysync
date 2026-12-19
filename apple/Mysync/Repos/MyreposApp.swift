import MysyncCore
import SwiftUI

@main
struct MyreposApp: App {
    @StateObject private var app = ReposApp.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let repos = app.repos {
                    RepoHomeView(repos: repos, signOut: app.signOut)
                        .modifier(AccountTheme(model: repos))
                        .transition(.opacity)
                } else {
                    SignInView(
                        systemImage: "arrow.triangle.branch", name: "myrepos", tagline: "Your git repositories, side by side.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                        .transition(.opacity)
                }
            }
            .animation(.easeInOut(duration: 0.25), value: app.repos == nil)
            .tint(.mysync)
        }
        // Sync when the app comes to the front, and for as long as it stays there.
        .onChange(of: phase) { phase in
            if phase == .active {
                app.cameToFront()
                app.repos?.start()
                // What the providers said a while ago is asked again.
                app.repos?.readIfOld()
            } else if phase == .background {
                app.repos?.leave()
            } else {
                app.repos?.stop()
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await ReposApp.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, if any. The session is the
/// one the other mysync apps use, kept in the Keychain they all share.
@MainActor
final class ReposApp: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = ReposApp()

    @Published private(set) var repos: ReposModel?
    /// Why the accounts of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""

    init() {
        guard let info = Keychain.load() else { return }
        (server, username) = (info.server, info.username)
        // The session ended on the server; the accounts are still here.
        if info.token.isEmpty { return }
        do {
            try open(info)
        } catch {
            // Nothing is removed: signing in again opens the same accounts.
            problem = "The accounts on this device could not be opened (\(words(error)))."
        }
    }

    /// Remembers the session and opens the accounts stored for its account.
    func signedIn(_ info: SessionInfo) throws {
        try Keychain.save(info)
        try open(info)
        problem = ""
    }

    /// This app's accounts leave the device, unsent changes included: the screen
    /// asks first when there are any. The other apps find the session gone
    /// when they are next opened; their records stay, unreadable without the key.
    func signOut() {
        guard let repos else { return }
        (server, username) = (repos.info.server, repos.info.username)
        repos.signOut()
        Keychain.clear()
        problem = ""
        self.repos = nil
    }

    /// The other apps share the session: one may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        let kept = Keychain.load()
        if let repos {
            if let kept, kept.token == repos.info.token, kept.username == repos.info.username, kept.server == repos.info.server { return }
            // Signed out over there, or signed in anew. The accounts stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            repos.stop()
            (server, username) = (repos.info.server, repos.info.username)
            problem = "Please sign in again."
            self.repos = nil
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil { problem = "" }
    }

    /// iOS woke the app while it is out of sight: one sync.
    func refreshInBackground() async {
        await BackgroundSync.run(repos)
    }

    private func open(_ info: SessionInfo) throws {
        let repos = try ReposModel(info: info)
        repos.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        repos.start()
        self.repos = repos
    }

    /// The server no longer knows the session. The accounts stay on this device,
    /// unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        // An answer that comes late, after signing in anew here or in
        // another app, ends nothing: that sign-in is another one.
        guard repos?.info.token == info.token else { return }
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        repos = nil
    }
}
