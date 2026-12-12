import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

/// The form a login is filled in on: a new one, or one being changed. A card,
/// an identity, a note and an SSH key are filled in here too; which lines a
/// card, an identity or an SSH key has is the core's to say.
struct LoginEditView: View {
    @ObservedObject var vault: VaultModel
    /// The login being changed; nil for a new one.
    let id: String?
    /// Called with the login's id once it is stored.
    let saved: (String) -> Void

    @State private var typed = TypedLogin(kind: "login", details: [], name: "", username: "", email: "", phone: "", password: "", url: "", totp: "", notes: "")
    /// What the form started with, to tell whether anything was typed.
    @State private var before = TypedLogin(kind: "login", details: [], name: "", username: "", email: "", phone: "", password: "", url: "", totp: "", notes: "")
    @State private var showingPassword = false
    @State private var length = 20.0
    @State private var upper = true
    @State private var digits = true
    @State private var symbols = true
    @State private var problem = ""
    @State private var confirmingDiscard = false
    @State private var confirmingNewKey = false
    @State private var choosingKeyFile = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    // What a new one is, is chosen here; one that exists stays what it is.
                    if id == nil {
                        Picker("Type", selection: $typed.kind) {
                            Text("Login").tag("login")
                            Text("Card").tag("card")
                            Text("Identity").tag("identity")
                            Text("Note").tag("note")
                            Text("SSH key").tag("ssh")
                        }
                    }
                    TextField("Name", text: $typed.name, prompt: Text("Name, such as “Bank”"))
                    if isLogin {
                        TextField("Username", text: $typed.username)
                            .textContentType(.username)
                            .keyboardType(.emailAddress)
                        // An account often goes by an email or a phone number, beside or instead of a username.
                        TextField("Email", text: $typed.email)
                            .textContentType(.emailAddress)
                            .keyboardType(.emailAddress)
                        TextField("Phone", text: $typed.phone)
                            .textContentType(.telephoneNumber)
                            .keyboardType(.phonePad)
                        TextField("Website", text: $typed.url, prompt: Text("Website"))
                            .keyboardType(.URL)
                    }
                }
                if !typed.details.isEmpty {
                    Section {
                        ForEach($typed.details, id: \.key) { $detail in
                            if detail.long {
                                // A private key: many lines, pasted whole.
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(detail.label)
                                    TextField(detail.label, text: $detail.value, prompt: Text(""), axis: .vertical)
                                        .font(.caption.monospaced())
                                        .lineLimit(3...8)
                                }
                            } else {
                                LabeledContent(detail.label) {
                                    TextField(detail.label, text: $detail.value, prompt: Text(detail.key == "port" ? "22" : detail.key == "hostKey" ? "Filled in on first connect" : detail.key.hasPrefix("passport") && detail.key != "passportNumber" ? "2031-04-30" : ""))
                                        .font(detail.secret ? .body.monospaced() : .body)
                                        .multilineTextAlignment(.trailing)
                                        .keyboardType(detail.key == "port" ? .numberPad : .default)
                                        // Not the Keychain's to offer or to keep.
                                        .textContentType(.oneTimeCode)
                                }
                            }
                        }
                    }
                }
                if typed.kind == "ssh" {
                    Section {
                        Button {
                            if line("privateKey").isEmpty { generateKey() } else { confirmingNewKey = true }
                        } label: {
                            Label("Make a new key pair", systemImage: "wand.and.stars")
                        }
                        .confirmationDialog("Replace the key in this form with a new one?", isPresented: $confirmingNewKey, titleVisibility: .visible) {
                            Button("Replace", role: .destructive, action: generateKey)
                            Button("Keep it", role: .cancel) {}
                        } message: {
                            Text("Servers that know the old public key will not accept the new one.")
                        }
                        Button { choosingKeyFile = true } label: {
                            Label("Choose a key file", systemImage: "doc")
                        }
                        .fileImporter(isPresented: $choosingKeyFile, allowedContentTypes: [.data, .text]) { result in
                            if case let .success(url) = result { readKey(url) }
                        }
                    } footer: {
                        Text("A new pair is Ed25519. For a key you already have, choose its private key file or paste it: its public key is filled in when you save. Add the public key to the server’s authorized_keys. The server key is the server’s own: Connect asks about it the first time and keeps it here.")
                    }
                }
                if isLogin {
                Section {
                    HStack {
                        Group {
                            if showingPassword {
                                TextField("Password", text: $typed.password)
                            } else {
                                SecureField("Password", text: $typed.password)
                            }
                        }
                        .font(.body.monospaced())
                        // Not the Keychain's to offer or to keep.
                        .textContentType(.oneTimeCode)
                        Button { showingPassword.toggle() } label: {
                            Image(systemName: showingPassword ? "eye.slash" : "eye")
                        }
                        .buttonStyle(.borderless)
                        .accessibilityLabel(showingPassword ? "Hide password" : "Show password")
                    }
                    Button(action: generate) { Label("Generate a password", systemImage: "wand.and.stars") }
                    HStack {
                        Text("\(Int(length)) characters").monospacedDigit()
                        Slider(value: $length, in: 8...64, step: 1)
                    }
                    Toggle("Capital letters", isOn: $upper)
                    Toggle("Digits", isOn: $digits)
                    Toggle("Symbols", isOn: $symbols)
                } header: {
                    Text("Password")
                }
                Section {
                    TextField("Key for one-time codes", text: $typed.totp, axis: .vertical)
                        .font(.body.monospaced())
                } footer: {
                    Text("Optional. The key a website shows when you set up an authenticator app, or the otpauth:// address behind its QR code.")
                }
                }
                Section("Notes") {
                    TextField("Notes", text: $typed.notes, axis: .vertical)
                        .lineLimit(3...)
                        .textInputAutocapitalization(.sentences)
                }
                if !problem.isEmpty {
                    Section { Text(problem).foregroundStyle(.red) }
                }
            }
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .navigationTitle("\(id == nil ? "New" : "Edit") \(kindName)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        if typed == before { dismiss() } else { confirmingDiscard = true }
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save", action: save).disabled(typed == before)
                }
            }
            .confirmationDialog("Discard what you typed?", isPresented: $confirmingDiscard, titleVisibility: .visible) {
                Button("Discard", role: .destructive) { dismiss() }
                Button("Keep editing", role: .cancel) {}
            }
        }
        // A slip of the finger must not lose what was typed.
        .interactiveDismissDisabled(typed != before)
        .onChange(of: typed.kind) { kind in
            // Another kind has other lines; the name and the notes stay.
            guard id == nil else { return }
            typed.details = loginDetails(kind: kind)
            before.kind = kind
            before.details = typed.details
        }
        .onAppear {
            guard let id, let login = vault.login(id) else { return }
            typed = TypedLogin(kind: login.kind, details: login.details, name: login.name, username: login.username, email: login.email, phone: login.phone, password: login.password, url: login.url, totp: login.totp, notes: login.notes)
            before = typed
        }
    }

    private var isLogin: Bool { typed.kind == "login" }

    /// What the entry is, in words: "card", "SSH key".
    private var kindName: String { typed.kind == "ssh" ? "SSH key" : typed.kind }

    private func line(_ key: String) -> String {
        (typed.details.first { $0.key == key }?.value ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func setLine(_ key: String, _ value: String) {
        guard let at = typed.details.firstIndex(where: { $0.key == key }) else { return }
        typed.details[at].value = value
    }

    /// What a key pair is made of is the core's to say. The public key says whose it is.
    private func generateKey() {
        do {
            let at = [line("sshUsername"), line("host")].filter { !$0.isEmpty }.joined(separator: "@")
            let pair = try generateSshKey(comment: at.isEmpty ? typed.name : at)
            setLine("privateKey", pair.privateKey)
            setLine("publicKey", pair.publicKey)
            problem = ""
        } catch {
            problem = words(error)
        }
    }

    /// Takes a private key from a file; its public key is filled in when the form is saved.
    private func readKey(_ url: URL) {
        // A file from the Files app is only readable between these two calls.
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let data = try? Data(contentsOf: url), data.count <= 64 * 1024, let text = String(data: data, encoding: .utf8) else {
            problem = "This file is not a private key."
            return
        }
        guard text.contains("PRIVATE KEY-----") else {
            let start = text.trimmingCharacters(in: .whitespacesAndNewlines)
            problem = start.hasPrefix("ssh-") || start.hasPrefix("ecdsa-")
                ? "This is a public key. Choose the private key: the file of the same name without “.pub”."
                : "This file is not a private key."
            return
        }
        setLine("privateKey", text)
        setLine("publicKey", "")
        problem = ""
    }

    /// What a password is made of is the core's to say.
    private func generate() {
        do {
            typed.password = try generatePassword(length: UInt32(length), upper: upper, digits: digits, symbols: symbols)
            showingPassword = true
            problem = ""
        } catch {
            problem = words(error)
        }
    }

    private func save() {
        do {
            let stored = try vault.save(id, typed)
            vault.say("\(kindName.prefix(1).uppercased() + kindName.dropFirst()) \(id == nil ? "added" : "saved").")
            saved(stored)
            dismiss()
        } catch {
            // What the core will not store, such as a key it cannot read.
            problem = words(error).prefix(1).uppercased() + words(error).dropFirst() + "."
        }
    }
}
