import MysyncCore
import SwiftUI

/// The repositories a filter takes, each with its copies side by side.
struct RepoListView: View {
    @ObservedObject var repos: ReposModel
    let filter: RepoFilter
    /// Opens the form of an account, or of a new one.
    let edit: (RepoAccount?) -> Void

    @State private var search = ""
    /// The repository whose copies are being brought up to date.
    @State private var updating: UpdatingRepo?

    /// What the filter takes, and of that what the search finds: by name,
    /// or by the owner of a copy.
    private var shown: [RepoRow] {
        let words = search.lowercased().split(separator: " ")
        return repos.rows.filter(filter.takes).filter { row in
            words.allSatisfy { word in
                row.name.lowercased().contains(word) || row.copies.contains { $0.repo.path.lowercased().contains(word) }
            }
        }
    }

    private var failed: [RepoAccount] {
        repos.accounts.filter { !(repos.loads[$0.id]?.problem ?? "").isEmpty }
    }

    private var cut: [RepoAccount] {
        repos.accounts.filter { repos.loads[$0.id]?.cut == true }
    }

    var body: some View {
        let shown = shown
        Group {
            if repos.accounts.isEmpty {
                VStack(spacing: 14) {
                    EmptyState(
                        systemImage: "arrow.triangle.branch",
                        title: repos.fetching ? "Fetching your accounts…" : "No accounts yet",
                        hint: "Add your accounts with GitHub and GitLab. Their repositories are listed here by name, each with its copies side by side: up to date, behind or missing."
                    )
                    Button("Add account") { edit(nil) }.buttonStyle(.borderedProminent)
                }
            } else {
                List {
                    if !failed.isEmpty || !cut.isEmpty {
                        Section {
                            ForEach(failed, id: \.id) { account in
                                Button { edit(account) } label: {
                                    Label {
                                        Text("\(account.name) could not be read. ").fontWeight(.semibold)
                                            + Text(repos.loads[account.id]?.problem ?? "")
                                    } icon: {
                                        Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
                                    }
                                    .font(.subheadline)
                                }
                                .buttonStyle(.plain)
                            }
                            ForEach(cut, id: \.id) { account in
                                Text("\(account.name) has more repositories than are read at once; only the first \(repos.loads[account.id]?.repos?.count ?? 0) are shown.")
                                    .font(.subheadline)
                            }
                        }
                    }
                    ForEach(shown, id: \.name) { row in
                        Section {
                            ForEach(Array(row.copies.enumerated()), id: \.offset) { _, copy in
                                CopyRow(copy: copy, account: repos.account(copy.account))
                            }
                            ForEach(row.missing, id: \.self) { id in
                                HStack {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(repos.account(id)?.name ?? "Account").font(.subheadline.weight(.semibold))
                                        Text("No copy here.").font(.subheadline).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Mark(text: "Missing", kind: "missing")
                                }
                            }
                            if row.behind, row.copies.count > 1 {
                                Button { updating = UpdatingRepo(row: row) } label: {
                                    Label("Bring up to date…", systemImage: "arrow.triangle.2.circlepath")
                                }
                            }
                        } header: {
                            RepoHeader(row: row)
                        }
                    }
                    if shown.isEmpty {
                        Section {
                            Text(nothing).foregroundStyle(.secondary)
                        }
                    }
                }
                .listStyle(.insetGrouped)
                .searchable(text: $search, prompt: "Search")
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .refreshable { await repos.read() }
            }
        }
        .sheet(item: $updating) { updating in RepoUpdateView(repos: repos, row: updating.row) }
        .navigationTitle(filter.name)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                if repos.reading {
                    ProgressView()
                } else {
                    Button { repos.read() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                        .disabled(repos.accounts.isEmpty)
                }
            }
        }
        .safeAreaInset(edge: .bottom) { ReposStatus(repos: repos) }
        .animation(.default, value: repos.said ?? repos.status)
    }

    private var nothing: String {
        if repos.rows.isEmpty { return repos.reading ? "Reading your repositories…" : "No repositories were found in your accounts." }
        return search.isEmpty ? "No repository is like that." : "No repository matches."
    }
}

/// A repository's name, and what is to say of its copies.
private struct RepoHeader: View {
    let row: RepoRow

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(row.name).font(.headline).foregroundStyle(.primary).textCase(nil)
            if !row.text.isEmpty {
                Label(row.text, systemImage: row.state == "same" ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                    .font(.footnote)
                    .foregroundStyle(row.state == "same" ? Color.mysync : Color.orange)
                    .textCase(nil)
            }
        }
        .padding(.bottom, 2)
    }
}

/// A word about a copy, as a small capsule: how it compares, or how its checks went.
private struct Mark: View {
    let text: String
    let kind: String

    private var color: Color {
        switch kind {
        case "failed": return .red
        case "newest", "passed": return .mysync
        default: return .orange
        }
    }

    var body: some View {
        Text(text)
            .font(.caption.weight(.semibold))
            .padding(.horizontal, 8)
            .padding(.vertical, 2)
            .foregroundStyle(color)
            .background(color.opacity(0.14), in: Capsule())
    }
}

/// How long ago, in a few words: "3 hours ago".
private func ago(_ milliseconds: Int64) -> String {
    let date = Date(timeIntervalSince1970: Double(milliseconds) / 1000)
    return date.formatted(.relative(presentation: .named))
}

/// One copy of a repository: where it is, its latest commit, and what is
/// going on there. A touch opens it at its provider.
private struct CopyRow: View {
    let copy: RepoCopy
    let account: RepoAccount?
    @Environment(\.openURL) private var openURL

    private var state: String? {
        switch copy.state {
        case "newest": return "Newest"
        case "behind": return "Behind"
        case "empty": return "Empty"
        case "differs": return "Differs"
        default: return nil
        }
    }

    private var checks: String? {
        switch copy.repo.ci {
        case "passed": return "Checks passed"
        case "failed": return "Checks failed"
        case "running": return "Checks running"
        default: return nil
        }
    }

    private var tags: String {
        let repo = copy.repo
        return [repo.private ? "private" : nil, repo.archived ? "archived" : nil, repo.fork ? "fork" : nil]
            .compactMap { $0 }.joined(separator: " · ")
    }

    private var facts: String {
        let repo = copy.repo
        let gitlab = account?.provider == "gitlab"
        var facts: [String] = []
        if !repo.branch.isEmpty { facts.append(repo.branch) }
        if let at = repo.committedAt { facts.append("committed \(ago(at))") }
        if let at = repo.activeAt { facts.append("\(gitlab ? "active" : "pushed") \(ago(at))") }
        if repo.requests > 0 {
            let what = gitlab ? "merge request" : "pull request"
            facts.append("\(repo.requests) \(what)\(repo.requests == 1 ? "" : "s") open")
        }
        return facts.joined(separator: " · ")
    }

    var body: some View {
        let repo = copy.repo
        Button {
            if let url = URL(string: repo.url), url.scheme == "https" || url.scheme == "http" { openURL(url) }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline) {
                    Text(account?.name ?? "Account").font(.subheadline.weight(.semibold))
                    Spacer()
                    if let state { Mark(text: state, kind: copy.state) }
                    if let checks { Mark(text: checks, kind: repo.ci) }
                }
                (Text(repo.path).foregroundColor(.mysync) + Text(tags.isEmpty ? "" : "  \(tags)").foregroundColor(.secondary).font(.footnote))
                    .font(.subheadline)
                if repo.commit.isEmpty {
                    Text("Nothing in it yet.").font(.subheadline).foregroundStyle(.secondary)
                } else {
                    (Text(String(repo.commit.prefix(7))).font(.footnote.monospaced()) + Text("  \(repo.title)").font(.subheadline))
                        .lineLimit(2)
                }
                if !facts.isEmpty {
                    Text(facts).font(.footnote).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
