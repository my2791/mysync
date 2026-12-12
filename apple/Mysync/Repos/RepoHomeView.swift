import MysyncCore
import SwiftUI

/// The account whose form is open; no id for a new one. (A sheet wants
/// something with an id.)
struct EditingAccount: Identifiable {
    let account: RepoAccount?
    var id: String { account?.id ?? "" }
}

/// The way in: what to show of the repositories, and whose they are.
struct RepoHomeView: View {
    @ObservedObject var repos: ReposModel
    let signOut: () -> Void

    /// The app opens on all the repositories.
    @State private var path: [RepoFilter] = [.all]
    @State private var editing: EditingAccount?
    @State private var showSettings = false
    @Environment(\.horizontalSizeClass) private var width

    /// On a wide screen the filters and the repositories are side by side.
    private var sideBySide: Bool { width == .regular }

    var body: some View {
        Group {
            if sideBySide {
                NavigationSplitView {
                    places.navigationSplitViewColumnWidth(min: 260, ideal: 320, max: 400)
                } detail: {
                    NavigationStack {
                        let filter = path.first ?? .all
                        RepoListView(repos: repos, filter: filter, edit: edit).id(filter)
                    }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $path) {
                    places.navigationDestination(for: RepoFilter.self) { filter in
                        RepoListView(repos: repos, filter: filter, edit: edit)
                    }
                }
            }
        }
        .sheet(item: $editing) { editing in RepoAccountView(repos: repos, account: editing.account) }
        .sheet(isPresented: $showSettings) { RepoSettingsView(repos: repos, signOut: signOut) }
        .alert("Sync", isPresented: Binding(get: { repos.notice != nil }, set: { if !$0 { repos.notice = nil } })) {
            Button("OK") {}
        } message: {
            Text(repos.notice ?? "")
        }
    }

    private func edit(_ account: RepoAccount?) {
        editing = EditingAccount(account: account)
    }

    /// The way to one filter: a link that pushes it, or beside the
    /// repositories a row that shows it is the open one.
    @ViewBuilder
    private func way(to filter: RepoFilter) -> some View {
        let row = FilterRow(systemImage: filter.systemImage, name: filter.name, count: repos.count(filter))
        if sideBySide {
            Button { path = [filter] } label: { row.contentShape(Rectangle()) }
                .buttonStyle(.plain)
                .listRowBackground((path.first ?? .all) == filter ? Color.mysync.opacity(0.14) : nil)
        } else {
            NavigationLink(value: filter) { row }
        }
    }

    /// The filters, then the accounts.
    private var places: some View {
        List {
            Section {
                ForEach(RepoFilter.allCases, id: \.self) { filter in way(to: filter) }
            }
            Section {
                ForEach(repos.accounts, id: \.id) { account in
                    Button { edit(account) } label: {
                        AccountRow(account: account, load: repos.loads[account.id]).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
                Button { edit(nil) } label: {
                    Label("Add account", systemImage: "plus")
                }
            } header: {
                Text("Accounts")
            } footer: {
                if repos.accounts.isEmpty {
                    Text(repos.fetching
                        ? "Fetching your accounts…"
                        : "Add your accounts with GitHub and GitLab, as many as you have. Their repositories are matched by name and shown side by side.")
                }
            }
        }
        .navigationTitle("Repos")
        .toolbar {
            ToolbarItem(placement: .navigationBarLeading) {
                Button { showSettings = true } label: { Label("Settings", systemImage: "gearshape") }
            }
        }
        .safeAreaInset(edge: .bottom) {
            // Beside the repositories, their screen already says how the sync stands.
            if !sideBySide { ReposStatus(repos: repos) }
        }
        .animation(.default, value: repos.said ?? repos.status)
    }
}

/// A filter, and how many repositories it takes.
struct FilterRow: View {
    let systemImage: String
    let name: String
    let count: Int

    var body: some View {
        HStack {
            Label(name, systemImage: systemImage)
            Spacer()
            if count > 0 {
                Text("\(count)").foregroundStyle(.secondary).monospacedDigit()
            }
        }
    }
}

/// "GitHub" or "GitLab".
func providerName(_ provider: String) -> String {
    provider == "gitlab" ? "GitLab" : "GitHub"
}

/// Where an account is, without the `https://`.
func place(of account: RepoAccount) -> String {
    account.host.hasPrefix("https://") ? String(account.host.dropFirst(8)) : account.host
}

/// An account: its name, where it is, and what its provider last said.
struct AccountRow: View {
    let account: RepoAccount
    let load: RepoLoad?

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(account.name)
                    if account.conflictOf != nil { TagChip(text: "Conflict copy") }
                }
                Text("\(providerName(account.provider)) · \(place(of: account))")
                    .font(.footnote).foregroundStyle(.secondary)
                if let load, !load.problem.isEmpty {
                    Text(load.problem).font(.footnote).foregroundStyle(.red)
                } else if let load, load.reading, load.repos == nil || load.partial {
                    Text(load.repos.map { "Reading… \($0.count) so far" } ?? "Reading…").font(.footnote).foregroundStyle(.secondary)
                } else if let repos = load?.repos {
                    let login = load?.login ?? ""
                    Text(howManyRepos(repos.count) + (load?.cut == true ? " and more" : "") + (login.isEmpty ? "" : " · \(login)"))
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if account.unsent {
                Image(systemName: "circle.fill").font(.system(size: 7)).foregroundStyle(.orange)
                    .accessibilityLabel("Not yet on the server")
            }
        }
    }
}

/// The sync in a few words, or what was just done.
struct ReposStatus: View {
    @ObservedObject var repos: ReposModel

    var body: some View {
        if let status = repos.said ?? repos.status {
            Label(status, systemImage: repos.said == nil ? icon : "checkmark.circle")
                .foregroundStyle(.secondary)
                .font(.footnote.weight(.medium))
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(.regularMaterial, in: Capsule())
                .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
                .padding(.bottom, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    private var icon: String {
        switch repos.connection {
        case .ok: return "arrow.triangle.2.circlepath"
        case .offline: return "wifi.slash"
        case .problem: return "exclamationmark.triangle"
        }
    }
}
