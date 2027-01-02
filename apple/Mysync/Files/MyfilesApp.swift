import FileProvider
import MysyncCore
import SwiftUI
import UIKit

final class ImportDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        ImportExecution.shared.register()
        ImportExecution.shared.clearOldActivities()
        BackgroundChunk.shared.recover()
        return true
    }
}

@main
struct MyfilesApp: App {
    @UIApplicationDelegateAdaptor(ImportDelegate.self) private var delegate
    @StateObject private var app = FilesApp.shared
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            Group {
                if let files = app.files {
                    FileHomeView(files: files, signOut: app.signOut)
                        .modifier(AccountTheme(model: files))
                        .id(ObjectIdentifier(files))
                        .transition(.opacity)
                } else {
                    SignInView(
                        systemImage: "folder", name: "myfiles", tagline: "Your encrypted files and documents.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                        .transition(.opacity)
                }
            }
            .animation(.easeInOut(duration: 0.25), value: app.files == nil)
            .tint(.mysync)
        }
        // Sync when the app comes to the front, and for as long as it stays there.
        .onChange(of: phase) { phase in
            if phase == .active {
                app.cameToFront()
                app.files?.start()
                app.files?.restoreImport()
            } else if phase == .background {
                ImportExecution.shared.leaving()
                app.files?.leave()
            } else {
                app.files?.stop()
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await FilesApp.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, if any. The session is the
/// one the other mysync apps use, kept in the Keychain they all share.
@MainActor
final class FilesApp: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = FilesApp()

    @Published private(set) var files: FilesModel?
    /// Why the accounts of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""

    // Serialize domain changes so a late add cannot undo sign-out.
    private var registration: Task<Void, Never>?

    private func updateLocation() {
        let previous = registration
        let info = files?.info
        // Signed out is what the Keychain says, not a store that failed to open.
        let signedOut = Keychain.load().map { $0.token.isEmpty } ?? true
        if signedOut { FilesDomain.disable() }
        registration = Task {
            await previous?.value
            do {
                if info == nil, !signedOut { return }
                let target = info.map(FilesDomain.domain)
                let domains = try await NSFileProviderManager.domains()
                for old in domains where old.identifier != target?.identifier {
                    try await NSFileProviderManager.remove(old)
                }
                guard let target, let info, files?.info.token == info.token,
                      Keychain.load()?.token == info.token else { return }
                try FilesDomain.enable(info)
                if !domains.contains(where: { $0.identifier == target.identifier }) {
                    try await NSFileProviderManager.add(target)
                }
                let manager = NSFileProviderManager(for: target)
                try await manager?.signalErrorResolved(NSFileProviderError(.notAuthenticated) as NSError)
                try await manager?.signalEnumerator(for: .workingSet)
            } catch {
                let message = "Apple Files could not update the myfiles location (\(error.localizedDescription))."
                if let files { files.failure = message } else { problem = message }
            }
        }
    }

    init() {
        // A forced quit can leave a decrypted preview behind.
        try? FileManager.default.removeItem(at: FilePreview.root)
        defer { updateLocation() }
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
        defer { updateLocation() }
        try Keychain.save(info)
        try open(info)
        problem = ""
    }

    /// This app's accounts leave the device, unsent changes included: the screen
    /// asks first when there are any. The other apps find the session gone
    /// when they are next opened; their records stay, unreadable without the key.
    func signOut() {
        defer { updateLocation() }
        guard let files else { return }
        (server, username) = (files.info.server, files.info.username)
        files.cancelImport()
        files.signOut()
        Keychain.clear()
        problem = ""
        self.files = nil
    }

    /// The other apps share the session: one may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        defer { updateLocation() }
        let kept = Keychain.load()
        if let files {
            if let kept, kept.token == files.info.token, kept.username == files.info.username, kept.server == files.info.server { return }
            // Signed out over there, or signed in anew. The accounts stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            files.cancelImport()
            files.stop()
            (server, username) = (files.info.server, files.info.username)
            problem = "Please sign in again."
            self.files = nil
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil { problem = "" }
    }

    /// iOS woke the app while it is out of sight: one sync.
    func refreshInBackground() async {
        await BackgroundSync.run(files)
    }

    private func open(_ info: SessionInfo) throws {
        let files = try FilesModel(info: info)
        files.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        files.start()
        self.files = files
    }

    /// The server no longer knows the session. The accounts stay on this device,
    /// unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        defer { updateLocation() }
        // An answer that comes late, after signing in anew here or in
        // another app, ends nothing: that sign-in is another one.
        guard files?.info.token == info.token else { return }
        files?.cancelImport()
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        files = nil
    }
}
