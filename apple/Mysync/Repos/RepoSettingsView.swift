import MysyncCore
import SwiftUI

/// What the app does with the accounts, and the way to the mysync account.
struct RepoSettingsView: View {
    @ObservedObject var repos: ReposModel
    let signOut: () -> Void

    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabeledContent("Accounts", value: "\(repos.accounts.count)")
                    LabeledContent("Repositories", value: "\(repos.rows.count)")
                    if let at = repos.readAt {
                        LabeledContent("Read", value: syncedWhen(at))
                    }
                } header: {
                    Text("GitHub and GitLab")
                } footer: {
                    Text("Your accounts are in the list of the first screen; touch one to change its name or its token, or to remove it. Their tokens are encrypted with your password like everything else in mysync. The repositories are read from this device, straight from GitHub and GitLab; what they last said is kept here, encrypted, so that the list is there at once the next time.")
                }
                PlainJsonExport(title: "Save provider accounts as JSON", filename: "myrepos-accounts",
                                warning: "Anyone with this file can read and use your repository access tokens. Git contents stay with the provider.") {
                    repos.replica.exportRepoAccountsJson()
                }
                Section {
                    NavigationLink {
                        AccountView(
                            account: repos.account,
                            info: repos.info,
                            warning: signOutWarning(unsent: repos.unsent, kept: "accounts with GitHub and GitLab"),
                            signOut: signOut
                        )
                    } label: {
                        Label("Account", systemImage: "person.crop.circle")
                    }
                } footer: {
                    Text("Password, two-step sign-in and signing out, for all the mysync apps alike.")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}
