import Foundation
import MysyncCore
import SwiftUI

/// A shell on an SSH key's server, as the screen sees it: what stage it is
/// at, what it asks, and the terminal's two wires. It reads the entry, has
/// the core hand over the key, and remembers the server's key in the entry.
/// The connection itself is `SSHSession`.
@MainActor
final class SSHShell: ObservableObject, Identifiable {
    enum Stage: Equatable {
        /// The key is protected: its passphrase is asked for, with what was wrong with the last one.
        case passphrase(String)
        case connecting
        case open
        /// Over, with why when it did not end by itself.
        case over(String?)
    }

    /// The server's key, seen for the first time: the user's to accept.
    struct ServerKey: Equatable {
        let line: String
        let fingerprint: String
    }

    @Published private(set) var stage = Stage.connecting
    @Published private(set) var asking: ServerKey?

    /// `ann@example.org`, for the top of the screen.
    let title: String
    /// Where the terminal takes what the server sent. Set by the terminal
    /// once it is on the screen; what came before is kept for it.
    var show: (([UInt8]) -> Void)? {
        didSet {
            guard let show, !waiting.isEmpty else { return }
            show(waiting)
            waiting = []
        }
    }

    private let vault: VaultModel
    private let entry: String
    private var session: SSHSession?
    private var waiting: [UInt8] = []
    private var answer: CheckedContinuation<Bool, Never>?
    private var size = (columns: 80, rows: 24)
    /// Counts the tries: what a try that was given up finds out late is dropped.
    private var tries = 0
    private var begun = false

    init(vault: VaultModel, login: Login) {
        self.vault = vault
        entry = login.id
        let line = { (key: String) in login.details.first { $0.key == key }?.value ?? "" }
        title = [line("sshUsername"), line("host")].filter { !$0.isEmpty }.joined(separator: "@")
    }

    /// The screen is up: connects, the first time it says so.
    func begin() {
        guard !begun else { return }
        begun = true
        connect()
    }

    /// Connects; with the passphrase once it was asked for.
    func connect(passphrase: String = "") {
        hangUp()
        tries += 1
        let mine = tries
        guard let login = vault.login(entry) else { return stage = .over("This entry is no longer there.") }
        let line = { (key: String) in
            (login.details.first { $0.key == key }?.value ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let (host, user, privateKey) = (line("host"), line("sshUsername"), line("privateKey"))
        guard !user.isEmpty else { return stage = .over("This entry has no username: add the one to sign in as.") }
        if passphrase.isEmpty, sshKeyNeedsPassphrase(privateKey: privateKey) { return stage = .passphrase("") }
        stage = .connecting

        let server = SSHSession.Server(
            // An address typed in brackets is meant without them.
            host: host.hasPrefix("[") && host.hasSuffix("]") ? String(host.dropFirst().dropLast()) : host,
            port: Int(line("port")) ?? 22,
            user: user
        )
        let (remembered, columns, rows) = (line("hostKey"), size.columns, size.rows)
        Task {
            do {
                // Opening a protected key is slow on purpose: not on the main thread.
                let key = try await Task.detached {
                    let key = try sshSigningKey(privateKey: privateKey, passphrase: passphrase)
                    return try SSHSession.key(algorithm: key.algorithm, secret: key.secret)
                }.value
                guard mine == tries else { return }
                // Every callback names its session: one that was hung up has nothing more to say.
                let box = Box()
                let session = SSHSession(
                    server: server,
                    key: key,
                    rememberedServerKey: remembered,
                    askAboutServerKey: { [weak self] line, fingerprint in
                        await self?.ask(ServerKey(line: line, fingerprint: fingerprint), for: box) ?? false
                    },
                    output: { [weak self] bytes in
                        DispatchQueue.main.async { self?.received(bytes, from: box) }
                    },
                    ended: { [weak self] problem in
                        DispatchQueue.main.async { self?.ended(problem?.message, from: box) }
                    }
                )
                box.session = session
                self.session = session
                try await session.start(columns: columns, rows: rows)
                guard mine == tries, self.session === session else { return session.close() }
                stage = .open
                // The screen may have turned, or the keyboard come up, meanwhile.
                session.resize(columns: self.size.columns, rows: self.size.rows)
            } catch {
                guard mine == tries, stage == .connecting else { return }
                let why = words(error)
                // A wrong passphrase is asked again, not the end of it.
                stage = sshKeyNeedsPassphrase(privateKey: privateKey) && why.contains("passphrase") ? .passphrase(why) : .over(why)
                session = nil
            }
        }
    }

    /// What was typed.
    func type(_ bytes: [UInt8]) {
        guard stage == .open else { return }
        session?.send(bytes)
    }

    /// The terminal's size, at first and whenever it changes.
    func resized(columns: Int, rows: Int) {
        guard columns > 0, rows > 0 else { return }
        size = (columns, rows)
        if stage == .open { session?.resize(columns: columns, rows: rows) }
    }

    /// The answer to `asking`. A key that is trusted is remembered in the
    /// entry (and so on every device), and must be the same from then on.
    func trust(_ yes: Bool) {
        if yes, let key = asking { remember(key.line) }
        asking = nil
        answer?.resume(returning: yes)
        answer = nil
    }

    /// The screen is closed: the shell ends with it.
    func close() {
        hangUp()
        stage = .over(nil)
    }

    private func hangUp() {
        tries += 1
        trust(false)
        session?.close()
        session = nil
    }

    private func ask(_ key: ServerKey, for box: Box) async -> Bool {
        guard box.session === session, answer == nil else { return false }
        asking = key
        return await withCheckedContinuation { answer = $0 }
    }

    private func received(_ bytes: [UInt8], from box: Box) {
        guard box.session === session else { return }
        if let show {
            show(bytes)
        } else {
            waiting.append(contentsOf: bytes)
        }
    }

    private func ended(_ why: String?, from box: Box) {
        guard box.session === session else { return }
        session = nil
        stage = .over(why)
    }

    private func remember(_ line: String) {
        guard let login = vault.login(entry) else { return }
        var details = login.details
        if let at = details.firstIndex(where: { $0.key == "hostKey" }) {
            details[at].value = line
        } else {
            details.append(LoginDetail(key: "hostKey", label: "Server key", value: line, secret: false, long: false))
        }
        let typed = TypedLogin(
            kind: login.kind, details: details, name: login.name, username: login.username, email: login.email,
            phone: login.phone, password: login.password, url: login.url, totp: login.totp, notes: login.notes
        )
        _ = try? vault.save(entry, typed)
    }

    /// Which session a callback is from.
    private final class Box: @unchecked Sendable {
        weak var session: SSHSession?
    }
}

/// The shell's screen: the terminal, and around it what stage the shell is at.
struct SSHScreen: View {
    @ObservedObject var shell: SSHShell
    @ObservedObject private var app = VaultApp.shared
    @Environment(\.dismiss) private var dismiss
    @State private var passphrase = ""

    var body: some View {
        NavigationStack {
            SSHTerminalView(shell: shell)
                .background(Color.black)
                .overlay {
                    if shell.stage == .connecting {
                        ProgressView("Connecting…")
                            .padding(20)
                            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
                    }
                }
                .safeAreaInset(edge: .bottom) {
                    if case let .over(why) = shell.stage {
                        VStack(spacing: 10) {
                            Text(why ?? "The shell has ended.")
                                .font(.callout)
                                .multilineTextAlignment(.center)
                            HStack(spacing: 24) {
                                Button("Connect again") { shell.connect() }
                                Button("Close") { leave() }
                            }
                        }
                        .padding()
                        .frame(maxWidth: .infinity)
                        .background(.regularMaterial)
                    }
                }
                .navigationTitle(shell.title)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Close") { leave() }
                    }
                }
        }
        .interactiveDismissDisabled()
        .alert("A server not seen before", isPresented: askingAboutKey, presenting: shell.asking) { _ in
            Button("Trust and connect") { shell.trust(true) }
            Button("Cancel", role: .cancel) { shell.trust(false) }
        } message: { key in
            Text("\(shell.title) shows a key with this fingerprint:\n\n\(key.fingerprint)\n\nIf you can, compare it with what the server itself says. Once trusted, it is remembered in this entry, and a server with another key is refused.")
        }
        .alert("Passphrase", isPresented: askingForPassphrase) {
            SecureField("Passphrase", text: $passphrase)
            Button("Connect") {
                // Nothing typed is no passphrase: it would only be asked again.
                if passphrase.isEmpty { leave() } else { shell.connect(passphrase: passphrase) }
                passphrase = ""
            }
            Button("Cancel", role: .cancel) { leave() }
        } message: {
            if case let .passphrase(problem) = shell.stage {
                Text(problem.isEmpty ? "The private key is protected by a passphrase. It is asked for every time, and kept nowhere." : problem)
            }
        }
        .onAppear { shell.begin() }
        .onDisappear { shell.close() }
        // The vault locked: nothing of it stays on the screen, a shell neither.
        .onChange(of: app.locked) { locked in
            if locked { leave() }
        }
    }

    private var askingAboutKey: Binding<Bool> {
        Binding { shell.asking != nil } set: { showing in
            if !showing, shell.asking != nil { shell.trust(false) }
        }
    }

    private var askingForPassphrase: Binding<Bool> {
        Binding {
            if case .passphrase = shell.stage { return true }
            return false
        } set: { _ in }
    }

    private func leave() {
        shell.close()
        dismiss()
    }
}
