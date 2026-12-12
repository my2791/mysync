import MysyncCore
import SwiftUI

/// The repository whose copies are to be brought up to date. (A sheet wants
/// something with an identity.)
struct UpdatingRepo: Identifiable {
    let row: RepoRow
    var id: String { row.name }
}

/// Brings one copy of a repository up to date with another: which one with
/// which is chosen here, and the app does the rest itself, straight between
/// the providers and this device.
struct RepoUpdateView: View {
    @ObservedObject var repos: ReposModel
    let row: RepoRow
    @Environment(\.dismiss) private var dismiss

    @State private var from: Int
    @State private var to: Int
    /// What is going on, while it is; nil when nothing is.
    @State private var doing: String?
    @State private var outcome: RepoUpdateOutcome?
    @State private var problem = ""

    init(repos: ReposModel, row: RepoRow) {
        self.repos = repos
        self.row = row
        // The newest copy is the one the others follow, unless told otherwise.
        let from = row.copies.firstIndex { $0.state == "newest" } ?? 0
        let behind = row.copies.indices.first { $0 != from && ["behind", "empty"].contains(row.copies[$0].state) }
        _from = State(initialValue: from)
        _to = State(initialValue: behind ?? (from == 0 ? 1 : 0))
    }

    private func name(_ copy: RepoCopy) -> String {
        repos.account(copy.account)?.name ?? "Account"
    }

    private func choices(_ title: String, _ chosen: Binding<Int>) -> some View {
        Picker(title, selection: chosen) {
            ForEach(row.copies.indices, id: \.self) { index in
                Text("\(name(row.copies[index])) · \(row.copies[index].repo.path)").tag(index)
            }
        }
    }

    var body: some View {
        let (source, target) = (row.copies[from], row.copies[to])
        NavigationStack {
            Form {
                Section {
                    choices("From", $from)
                    choices("To", $to)
                } footer: {
                    Text("Brings the branch \(source.repo.branch) and the tags of \(target.repo.path) at \(name(target)) up to date with \(name(source)). Nothing is overwritten: when \(name(target)) has commits that \(name(source)) does not have, it is left as it is. The commits go from \(name(source)) to this device and from here to \(name(target)), and nowhere else.")
                }
                .disabled(doing != nil)
                Section {
                    if let doing {
                        HStack(spacing: 10) {
                            ProgressView()
                            Text(doing)
                        }
                    } else if let outcome {
                        Label(outcome.text, systemImage: "checkmark.circle.fill").foregroundStyle(Color.mysync)
                        if !outcome.note.isEmpty { Text(outcome.note).foregroundStyle(.secondary) }
                    } else {
                        Button("Bring up to date") { run(source, target) }
                    }
                    if !problem.isEmpty {
                        Text(problem).foregroundStyle(.red)
                    }
                }
            }
            // Choosing the same copy on both sides swaps them.
            .onChange(of: from) { [from] chosen in
                if chosen == to { to = from }
                again()
            }
            .onChange(of: to) { [to] chosen in
                if chosen == from { from = to }
                again()
            }
            .navigationTitle(row.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(outcome == nil ? "Cancel" : "Done") { dismiss() }.disabled(doing != nil)
                }
            }
            .interactiveDismissDisabled(doing != nil)
        }
    }

    /// Another choice: what was said of the last one no longer holds.
    private func again() {
        outcome = nil
        problem = ""
    }

    @MainActor
    private func run(_ source: RepoCopy, _ target: RepoCopy) {
        problem = ""
        doing = "Starting…"
        Task {
            do {
                outcome = try await repos.bringUpToDate(from: source, to: target) { doing = $0 }
            } catch {
                problem = sentence(error)
            }
            doing = nil
        }
    }
}
