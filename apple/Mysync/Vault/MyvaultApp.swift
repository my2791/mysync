import LocalAuthentication
import MysyncCore
import SwiftUI

@main
struct MyvaultApp: App {
    @StateObject private var app = VaultApp.shared
    @Environment(\.scenePhase) private var phase
    @State private var cover = PrivacyCover()

    var body: some Scene {
        WindowGroup {
            Group {
                if let vault = app.vault {
                    if app.locked {
                        LockView(app: app, vault: vault)
                            .modifier(AccountTheme(model: vault))
                    } else {
                        LoginListView(vault: vault, lock: app.lock, signOut: app.signOut)
                            .modifier(AccountTheme(model: vault))
                    }
                } else {
                    SignInView(
                        systemImage: "key.fill", name: "myvault", tagline: "Your logins, encrypted on this device.",
                        problem: app.problem, lastServer: app.server, lastUsername: app.username, signedIn: app.signedIn
                    )
                }
            }
            .animation(.easeInOut(duration: 0.2), value: app.locked)
            .animation(.easeInOut(duration: 0.25), value: app.vault == nil)
            .tint(.mysync)
        }
        .onChange(of: phase) { phase in
            // Nothing of the vault shows in the app switcher: it is covered
            // as soon as the app is no longer in front, and uncovered only
            // once it is settled whether the vault is locked.
            if phase != .active, app.vault != nil { cover.show() }
            switch phase {
            case .active:
                app.cameToFront()
                cover.hide()
            case .background: app.wentAway()
            default: break
            }
        }
        // And now and then while it is out of sight, when iOS gives it a moment.
        .backgroundTask(.appRefresh(BackgroundSync.id)) {
            await VaultApp.shared.refreshInBackground()
        }
    }
}

/// Which account this device is signed in to, and whether the vault is open.
///
/// The session is the one the notes app uses, kept in the Keychain both
/// share. The lock is this app's own: the vault opens after Face ID (or
/// Touch ID, or the device's passcode), and closes again when the app has
/// been out of sight for a minute.
@MainActor
final class VaultApp: ObservableObject {
    /// The one of this run of the app: the screens' and, when iOS wakes the
    /// app out of sight, the background refresh's.
    static let shared = VaultApp()

    /// How long the app may be out of sight and still be open on return.
    private static let grace = 60.0

    @Published private(set) var vault: VaultModel?
    @Published private(set) var locked = true
    /// Why the logins of the remembered session could not be opened.
    @Published private(set) var problem = ""
    /// The account last used here, to fill in the sign-in form.
    private(set) var server = ""
    private(set) var username = ""
    private var leftAt: Date?

    init() {
        guard let info = Keychain.load() else { return }
        (server, username) = (info.server, info.username)
        // The session ended on the server; the logins are still here.
        if info.token.isEmpty { return }
        do {
            try open(info)
        } catch {
            // Nothing is removed: signing in again opens the same logins.
            problem = "The logins on this device could not be opened (\(words(error)))."
        }
    }

    /// Remembers the session and opens the logins stored for its account.
    func signedIn(_ info: SessionInfo) throws {
        try Keychain.save(info)
        try open(info)
        problem = ""
        // The password was typed a moment ago: no need to ask who this is.
        locked = false
    }

    /// Nothing of the account stays in this app, unsent changes included:
    /// the screen asks first when there are any. The notes app is signed out
    /// with it, since the session is one.
    func signOut() {
        guard let vault else { return }
        (server, username) = (vault.info.server, vault.info.username)
        vault.signOut()
        Keychain.clear()
        AutoFillSuggestions.clear()
        problem = ""
        self.vault = nil
    }

    func lock() {
        locked = true
    }

    /// Asks the device who is holding it. A device with no passcode has
    /// nothing to ask with, and the vault opens; for any other reason the
    /// device cannot ask, it stays closed.
    func unlock() async {
        let context = LAContext()
        var reason: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &reason) else {
            if reason?.code == LAError.passcodeNotSet.rawValue { locked = false }
            return
        }
        let passed = (try? await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: "Unlock your logins")) ?? false
        if passed {
            leftAt = nil
            locked = false
        }
    }

    func wentAway() {
        if leftAt == nil { leftAt = Date() }
        vault?.leave()
    }

    /// The notes app shares the session: it may have signed in or out since
    /// this app was last in front.
    func cameToFront() {
        if let leftAt, Date().timeIntervalSince(leftAt) > Self.grace { locked = true }
        leftAt = nil
        let kept = Keychain.load()
        if let vault {
            if let kept, kept.token == vault.info.token, kept.username == vault.info.username, kept.server == vault.info.server {
                // AutoFill may have been turned on in the iPhone's Settings meanwhile.
                AutoFillSuggestions.offer(vault.logins, passkeys: vault.replica.passkeys(), again: true)
                // The AutoFill extension may have kept a new passkey meanwhile.
                vault.adopt()
                vault.start()
                return
            }
            // Signed out over there, or signed in anew. The logins stay on
            // this device, unsent changes included; without the key nobody
            // can read them.
            vault.stop()
            (server, username) = (vault.info.server, vault.info.username)
            problem = "Please sign in again."
            self.vault = nil
            AutoFillSuggestions.clear()
        }
        guard let kept, !kept.token.isEmpty else { return }
        (server, username) = (kept.server, kept.username)
        if (try? open(kept)) != nil {
            problem = ""
            locked = true
        }
    }

    /// iOS woke the app while it is out of sight: one sync. The lock is not touched.
    func refreshInBackground() async {
        await BackgroundSync.run(vault)
    }

    private func open(_ info: SessionInfo) throws {
        // Where the AutoFill extension can read them too, still encrypted.
        let vault = try VaultModel(info: info, folder: SharedFolder.vault)
        vault.sessionEnded = { [weak self] in self?.sessionEnded(info) }
        vault.start()
        self.vault = vault
    }

    /// The server no longer knows the session. The logins stay on this
    /// device, unsent changes included, and sync again after signing in.
    private func sessionEnded(_ info: SessionInfo) {
        // An answer that comes late, after signing in anew here or in the
        // other app, ends nothing: that sign-in is another one.
        guard vault?.info.token == info.token else { return }
        if Keychain.load()?.token == info.token {
            try? Keychain.save(SessionInfo(server: info.server, username: info.username, token: "", masterKey: ""))
        }
        (server, username) = (info.server, info.username)
        problem = "Please sign in again."
        vault = nil
        AutoFillSuggestions.clear()
    }
}

/// The vault, closed.
struct LockView: View {
    @ObservedObject var app: VaultApp
    @ObservedObject var vault: VaultModel
    @State private var confirmingSignOut = false

    var body: some View {
        VStack(spacing: 14) {
            Spacer()
            Image(systemName: "lock.fill")
                .font(.system(size: 52))
                .foregroundStyle(Color.mysync)
            Text("myvault is locked").font(.title2.bold())
            Text(vault.info.username).foregroundStyle(.secondary)
            Button {
                Task { await app.unlock() }
            } label: {
                Label("Unlock", systemImage: "faceid")
                    .fontWeight(.semibold)
                    .padding(.horizontal, 18)
                    .padding(.vertical, 6)
            }
            .buttonStyle(.borderedProminent)
            .padding(.top, 10)
            Spacer()
            Button("Sign out") { confirmingSignOut = true }
                .font(.subheadline)
                .padding(.bottom, 20)
        }
        .frame(maxWidth: .infinity)
        .background(Color(.systemGroupedBackground).ignoresSafeArea())
        // Asks at once, so that opening the app is one glance.
        .task { await app.unlock() }
        .alert("Sign out?", isPresented: $confirmingSignOut) {
            Button("Sign out", role: .destructive, action: app.signOut)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(signOutWarning(unsent: vault.unsent, kept: "logins"))
        }
    }
}
