import MysyncCore
import SwiftUI

@main
struct MytasksApp: App {
    @StateObject private var app = TasksApp.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let tasks = app.tasks {
                    TaskHomeView(tasks: tasks, signOut: app.signOut)
                        .modifier(AccountTheme(model: tasks))
                        .transition(.opacity)
                } else {
                    SignInView(
                        systemImage: "checklist", name: "mytasks", tagline: "Your tasks, encrypted on this device.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                        .transition(.opacity)
                }
            }
            .animation(.easeInOut(duration: 0.25), value: app.tasks == nil)
            .tint(.mysync)
        }
        // Sync when the app comes to the front, and for as long as it stays there.
        .onChange(of: phase) { phase in
            if phase == .active {
                app.cameToFront()
                // What is due today is another thing tomorrow.
                app.tasks?.refresh()
                app.tasks?.start()
            } else if phase == .background {
                app.tasks?.leave()
            } else {
                app.tasks?.stop()
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await TasksApp.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, if any. The session is the
/// one the notes app and the vault use, kept in the Keychain all three share.
@MainActor
final class TasksApp: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = TasksApp()

    @Published private(set) var tasks: TasksModel?
    /// Why the tasks of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""

    init() {
        guard let info = Keychain.load() else { return }
        (server, username) = (info.server, info.username)
        // The session ended on the server; the tasks are still here.
        if info.token.isEmpty { return }
        do {
            try open(info)
        } catch {
            // Nothing is removed: signing in again opens the same tasks.
            problem = "The tasks on this device could not be opened (\(words(error)))."
        }
    }

    /// Remembers the session and opens the tasks stored for its account.
    func signedIn(_ info: SessionInfo) throws {
        try Keychain.save(info)
        try open(info)
        problem = ""
    }

    /// This app's tasks leave the device, unsent changes included: the screen
    /// asks first when there are any. The other apps find the session gone
    /// when they are next opened; their records stay, unreadable without the key.
    func signOut() {
        guard let tasks else { return }
        (server, username) = (tasks.info.server, tasks.info.username)
        tasks.signOut()
        Keychain.clear()
        problem = ""
        self.tasks = nil
    }

    /// The other apps share the session: one may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        let kept = Keychain.load()
        if let tasks {
            if let kept, kept.token == tasks.info.token, kept.username == tasks.info.username, kept.server == tasks.info.server { return }
            // Signed out over there, or signed in anew. The tasks stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            tasks.stop()
            (server, username) = (tasks.info.server, tasks.info.username)
            problem = "Please sign in again."
            self.tasks = nil
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil { problem = "" }
    }

    /// iOS woke the app while it is out of sight: one sync.
    func refreshInBackground() async {
        await BackgroundSync.run(tasks)
    }

    private func open(_ info: SessionInfo) throws {
        let tasks = try TasksModel(info: info)
        tasks.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        tasks.start()
        self.tasks = tasks
    }

    /// The server no longer knows the session. The tasks stay on this device,
    /// unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        // An answer that comes late, after signing in anew here or in
        // another app, ends nothing: that sign-in is another one.
        guard tasks?.info.token == info.token else { return }
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        tasks = nil
    }
}
