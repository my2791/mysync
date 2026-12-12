import MysyncCore
import SwiftUI
import UIKit

/// One login: what is in it, each part ready to copy.
struct LoginView: View {
    @ObservedObject var vault: VaultModel
    let id: String
    /// Takes this login off the screen: it was deleted, here or elsewhere.
    let close: () -> Void

    @State private var showingPassword = false
    @State private var editing = false
    @State private var showingHistory = false
    /// A shell on an SSH key's server, while its screen is up.
    @State private var shell: SSHShell?

    var body: some View {
        // Read at every change, so that a sync shows at once.
        let login = vault.logins.first { $0.id == id }
        List {
            if let login {
                if login.conflictOf != nil {
                    Section {
                        Label {
                            Text("**Conflict copy.** This login was changed on two devices at once. This is the version from this device; the other login has the other one. Keep the right one and delete the other.")
                                .font(.footnote)
                        } icon: {
                            Image(systemName: "arrow.triangle.branch")
                        }
                        .foregroundStyle(.orange)
                        .listRowBackground(Color.orange.opacity(0.12))
                    }
                }
                if login.kind == "passkey" {
                    Section {
                        Label("Passkey", systemImage: "person.badge.key")
                    } footer: {
                        Text("Signs you in to \(login.host) without a password. Where the site asks for a passkey, choose myvault; it must be turned on under AutoFill & Passwords in the iPhone’s Settings.")
                    }
                }
                if !login.account.isEmpty || !login.password.isEmpty || !login.totp.isEmpty {
                Section {
                    if !login.username.isEmpty {
                        Field(label: "Username", value: login.username) { copied("Username", login.username) }
                    }
                    if !login.email.isEmpty {
                        Field(label: "Email", value: login.email) { copied("Email", login.email) }
                    }
                    if !login.phone.isEmpty {
                        Field(label: "Phone", value: login.phone) { copied("Phone", login.phone) }
                    }
                    if !login.password.isEmpty {
                        Field(
                            label: "Password",
                            value: showingPassword ? login.password : String(repeating: "•", count: 10),
                            monospaced: true
                        ) {
                            copied("Password", login.password)
                        } extra: {
                            Button { showingPassword.toggle() } label: {
                                Image(systemName: showingPassword ? "eye.slash" : "eye")
                            }
                            .accessibilityLabel(showingPassword ? "Hide password" : "Show password")
                        }
                    }
                    if !login.totp.isEmpty { OneTimeCodeRow(key: login.totp) { copied("Code", $0) } }
                }
                }
                // An SSH key's server: a shell on it right here, with this key;
                // or handed to another SSH app, if this device has one.
                if login.kind == "ssh", !login.command.isEmpty, let link = login.link.flatMap(URL.init(string:)) {
                    Section {
                        Button {
                            shell = SSHShell(vault: vault, login: login)
                        } label: {
                            Label("Connect", systemImage: "terminal")
                        }
                        Button {
                            connect(link, login.command)
                        } label: {
                            Label("Open in another SSH app", systemImage: "arrow.up.forward.app")
                        }
                        Field(label: "Command", value: login.command, monospaced: true) {
                            copy(login.command)
                            vault.say("Command copied.")
                        }
                    } footer: {
                        Text("Connect opens a shell on the server here, signed in with this key, straight from this device. The shell ends when the vault locks. Another SSH app has to be given the key once, by copying the private key into it.")
                    }
                }
                // The lines of a card, an identity or an SSH key that are filled in.
                let details = login.details.filter { !$0.value.isEmpty }
                if !details.isEmpty {
                    Section {
                        ForEach(details, id: \.key) { detail in
                            DetailRow(detail: detail) { copied(detail.label, detail.value) }
                        }
                    }
                }
                if !login.url.isEmpty {
                    Section {
                        Field(label: "Website", value: login.url) {
                            copied("Website", login.url)
                        } extra: {
                            if let link = login.link.flatMap(URL.init(string:)) {
                                Link(destination: link) { Image(systemName: "safari") }
                                    .accessibilityLabel("Open website")
                            }
                        }
                    }
                }
                if !login.notes.isEmpty {
                    Section("Notes") {
                        Text(login.notes).textSelection(.enabled)
                    }
                }
                Section {
                } footer: {
                    Text("Changed \(Date(timeIntervalSince1970: Double(login.updatedAt) / 1000).formatted(date: .abbreviated, time: .shortened))")
                }
            }
        }
        .buttonStyle(.borderless)
        .navigationTitle(login?.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) { VaultStatus(vault: vault) }
        .animation(.default, value: vault.said ?? vault.status)
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button("Edit") { editing = true }
                Menu {
                    Button { showingHistory = true } label: { Label("History", systemImage: "clock.arrow.circlepath") }
                    Button(role: .destructive) {
                        vault.trash(id)
                        vault.say("Moved to the bin.")
                        close()
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                } label: {
                    Label("More", systemImage: "ellipsis.circle")
                }
            }
        }
        .sheet(isPresented: $editing) {
            LoginEditView(vault: vault, id: id) { _ in }
        }
        .sheet(isPresented: $showingHistory) {
            LoginHistoryView(vault: vault, id: id)
        }
        .fullScreenCover(item: $shell) { shell in
            SSHScreen(shell: shell)
        }
        .onChange(of: login == nil) { gone in
            // Deleted on another device.
            if gone { close() }
        }
    }

    /// Hands the server to whichever app opens `ssh://` addresses. Without
    /// one, the command is copied, for a terminal elsewhere.
    private func connect(_ link: URL, _ command: String) {
        UIApplication.shared.open(link) { opened in
            guard !opened else { return }
            copy(command)
            vault.say("No SSH app on this device opened it. The command is copied.")
        }
    }

    private func copied(_ what: String, _ value: String) {
        copy(value)
        vault.say("\(what) copied. It leaves the clipboard in a minute.")
    }
}

/// One line of a card, an identity or an SSH key; what is secret shows only when asked.
private struct DetailRow: View {
    let detail: LoginDetail
    let copy: () -> Void
    @State private var showing = false

    var body: some View {
        if detail.secret {
            // A private key is shown whole once it is asked for.
            Field(label: detail.label, value: showing ? detail.value : String(repeating: "•", count: 10), monospaced: true, lines: detail.long && showing ? nil : 2) {
                copy()
            } extra: {
                Button { showing.toggle() } label: {
                    Image(systemName: showing ? "eye.slash" : "eye")
                }
                .accessibilityLabel("\(showing ? "Hide" : "Show") \(detail.label.lowercased())")
            }
        } else {
            Field(label: detail.label, value: detail.value) { copy() }
        }
    }
}

/// One part of a login: what it is, its value, and a button that copies it.
struct Field<Extra: View>: View {
    let label: String
    let value: String
    var monospaced = false
    /// How many lines of the value show; nil for all of them.
    var lines: Int? = 2
    let copy: () -> Void
    @ViewBuilder var extra: () -> Extra

    var body: some View {
        HStack(spacing: 14) {
            VStack(alignment: .leading, spacing: 3) {
                Text(label).font(.caption).foregroundStyle(.secondary)
                Text(value)
                    .font(lines == nil ? .caption.monospaced() : monospaced ? .body.monospaced() : .body)
                    .lineLimit(lines)
            }
            Spacer(minLength: 4)
            extra()
            Button(action: copy) { Image(systemName: "doc.on.doc") }
                .accessibilityLabel("Copy \(label.lowercased())")
        }
        .padding(.vertical, 2)
    }
}

extension Field where Extra == EmptyView {
    init(label: String, value: String, monospaced: Bool = false, copy: @escaping () -> Void) {
        self.init(label: label, value: value, monospaced: monospaced, copy: copy) { EmptyView() }
    }
}

/// The code an authenticator app would show, counting down to the next one.
/// What the code is, and for how long, is the core's to say.
private struct OneTimeCodeRow: View {
    let key: String
    let copy: (String) -> Void

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
            if let code = totpCode(key: key, now: now()) {
                Field(label: "One-time code", value: spaced(code.code), monospaced: true) {
                    copy(code.code)
                } extra: {
                    ZStack {
                        Circle().stroke(Color.secondary.opacity(0.2), lineWidth: 3)
                        Circle()
                            .trim(from: 0, to: Double(code.secondsLeft) / Double(max(code.period, 1)))
                            .stroke(code.secondsLeft <= 5 ? Color.orange : Color.mysync, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                            .rotationEffect(.degrees(-90))
                        Text("\(code.secondsLeft)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    .frame(width: 28, height: 28)
                    .accessibilityLabel("\(code.secondsLeft) seconds left")
                }
            } else {
                Text("The key for one-time codes cannot be read.").foregroundStyle(.secondary)
            }
        }
    }

    /// "123 456": easier to read and to type.
    private func spaced(_ code: String) -> String {
        let half = code.count / 2
        return code.count < 6 ? code : "\(code.prefix(half)) \(code.suffix(code.count - half))"
    }
}

/// Every version of a login the server has, newest first; any of them can be
/// looked at and brought back.
struct LoginHistoryView: View {
    @ObservedObject var vault: VaultModel
    let id: String

    @State private var versions: [LoginVersion]?
    @State private var problem = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if let versions, versions.isEmpty {
                    EmptyState(systemImage: "clock", title: "No history yet.", hint: "This login has not reached the server yet.")
                } else if let versions {
                    List(versions, id: \.rev) { version in
                        NavigationLink {
                            VersionView(version: version) { login in
                                vault.revert(id, to: login)
                                vault.say("Version restored.")
                                dismiss()
                            }
                        } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(stamp(version.at))
                                Text(version.what).font(.footnote).foregroundStyle(.secondary)
                            }
                            .padding(.vertical, 2)
                        }
                    }
                } else if problem.isEmpty {
                    ProgressView("Loading…")
                } else {
                    EmptyState(systemImage: "wifi.slash", title: "The history could not be loaded.", hint: problem)
                }
            }
            .navigationTitle("History")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .task {
            do {
                versions = try await vault.history(id)
            } catch {
                problem = words(error)
            }
        }
    }
}

private func stamp(_ milliseconds: Int64) -> String {
    Date(timeIntervalSince1970: Double(milliseconds) / 1000).formatted(date: .abbreviated, time: .shortened)
}

/// One version: what the login was then.
private struct VersionView: View {
    let version: LoginVersion
    let restore: (Login) -> Void
    @State private var showingPassword = false

    var body: some View {
        List {
            if let login = version.login {
                LabeledContent("Name", value: login.title)
                if !login.username.isEmpty { LabeledContent("Username", value: login.username) }
                if !login.email.isEmpty { LabeledContent("Email", value: login.email) }
                if !login.phone.isEmpty { LabeledContent("Phone", value: login.phone) }
                if !login.password.isEmpty {
                    LabeledContent("Password") {
                        Text(showingPassword ? login.password : String(repeating: "•", count: 10)).font(.body.monospaced())
                        Button { showingPassword.toggle() } label: {
                            Image(systemName: showingPassword ? "eye.slash" : "eye")
                        }
                        .buttonStyle(.borderless)
                    }
                }
                if !login.url.isEmpty { LabeledContent("Website", value: login.url) }
                if !login.totp.isEmpty { LabeledContent("One-time codes", value: "Set up") }
                ForEach(login.details.filter { !$0.value.isEmpty }, id: \.key) { detail in
                    if detail.secret {
                        LabeledContent(detail.label) {
                            Text(showingPassword ? detail.value : String(repeating: "•", count: 10)).font(.body.monospaced())
                            Button { showingPassword.toggle() } label: {
                                Image(systemName: showingPassword ? "eye.slash" : "eye")
                            }
                            .buttonStyle(.borderless)
                        }
                    } else {
                        LabeledContent(detail.label, value: detail.value)
                    }
                }
                if !login.notes.isEmpty { Text(login.notes) }
            } else {
                Text(version.deleted ? "The login was deleted here." : "This version cannot be read.")
                    .foregroundStyle(.secondary)
            }
        }
        .navigationTitle(stamp(version.at))
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) {
            if let login = version.login {
                Button { restore(login) } label: {
                    Label("Restore this version", systemImage: "arrow.uturn.backward")
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                }
                .buttonStyle(.borderedProminent)
                .padding()
            }
        }
    }
}
