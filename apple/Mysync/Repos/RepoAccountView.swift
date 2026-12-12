import MysyncCore
import SwiftUI

/// The form an account is written in: a new one, or one that is there.
struct RepoAccountView: View {
    @ObservedObject var repos: ReposModel
    /// The account to change; nil for a new one.
    let account: RepoAccount?

    @State private var provider: String
    @State private var name: String
    @State private var host: String
    @State private var token = ""
    @State private var problem = ""
    @State private var confirmingRemove = false
    @Environment(\.dismiss) private var dismiss

    init(repos: ReposModel, account: RepoAccount?) {
        self.repos = repos
        self.account = account
        let provider = account?.provider ?? "github"
        _provider = State(initialValue: provider)
        _name = State(initialValue: account?.name ?? "")
        // The provider's own site is the rule, and is not written out.
        let own = account.map { $0.host == "https://\($0.provider).com" } ?? true
        _host = State(initialValue: own ? "" : account.map(place(of:)) ?? "")
    }

    /// Where a token for this account is made.
    private var tokenPage: URL? {
        let typed = host.trimmingCharacters(in: .whitespaces)
        let plain = !typed.isEmpty && typed.allSatisfy { $0.isLetter || $0.isNumber || ".-:".contains($0) }
        let site = plain ? "https://\(typed)" : "https://\(provider).com"
        return URL(string: site + (provider == "gitlab" ? "/-/user_settings/personal_access_tokens" : "/settings/personal-access-tokens"))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("Provider", selection: $provider) {
                        Text("GitHub").tag("github")
                        Text("GitLab").tag("gitlab")
                    }
                    .pickerStyle(.segmented)
                    TextField("Name", text: $name, prompt: Text(providerName(provider)))
                        .autocorrectionDisabled()
                    TextField("Address", text: $host, prompt: Text(provider == "gitlab" ? "gitlab.com" : "github.com"))
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } footer: {
                    Text("The address is only for a server of your own.")
                }
                Section {
                    SecureField("Token", text: $token, prompt: Text(account == nil ? "Token" : "Unchanged"))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    if let tokenPage {
                        Link("Make one at \(providerName(provider))", destination: tokenPage)
                    }
                } footer: {
                    Text(provider == "gitlab"
                        ? "A personal access token with the read_api scope. To bring copies up to date, add read_repository, and write_repository where copies are to be written. The app only reads with it, unless you ask it to bring a copy up to date."
                        : "A fine-grained token with read-only access to Contents, Metadata, Pull requests and Commit statuses of all repositories; or a classic token with the repo scope. To bring its copies up to date, Contents needs to be read and write. The app only reads with it, unless you ask it to bring a copy up to date.")
                }
                if !problem.isEmpty {
                    Section {
                        Text(problem).foregroundStyle(.red)
                    }
                }
                if account != nil {
                    Section {
                        Button("Remove account", role: .destructive) { confirmingRemove = true }
                    }
                }
            }
            .navigationTitle(account == nil ? "Add account" : "Edit account")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save", action: save)
                }
            }
            .confirmationDialog(
                "Remove the account “\(account?.name ?? "")”?", isPresented: $confirmingRemove, titleVisibility: .visible
            ) {
                Button("Remove account", role: .destructive) {
                    if let account {
                        repos.delete(account.id)
                        repos.say("“\(account.name)” is removed.")
                    }
                    dismiss()
                }
            } message: {
                Text("Its token is removed from all your devices. Nothing changes at \(providerName(account?.provider ?? provider)).")
            }
        }
    }

    private func save() {
        do {
            try repos.save(account?.id, TypedRepoAccount(provider: provider, host: host, name: name, token: token))
            dismiss()
        } catch {
            problem = sentence(error)
        }
    }
}
