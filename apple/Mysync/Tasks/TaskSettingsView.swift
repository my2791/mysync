import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

/// A copy of all tasks, and the way to the account.
struct TaskSettingsView: View {
    @ObservedObject var tasks: TasksModel
    let signOut: () -> Void

    /// What was just done.
    @State private var done = ""
    /// The copy of all tasks about to be saved, while the system asks where.
    @State private var export: JsonFile?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                if !done.isEmpty {
                    Section {
                        Label(done, systemImage: "checkmark.circle.fill").foregroundStyle(Color.mysync)
                    }
                }
                Section {
                    Button {
                        export = JsonFile(data: tasks.exportJson())
                    } label: {
                        Label("Export all tasks", systemImage: "square.and.arrow.up")
                    }
                } header: {
                    Text("Backup")
                } footer: {
                    Text("The export is a .json file with every list and task, done ones included, readable without mysync; keep one somewhere that is not this device or your server.")
                }
                AppTransfer(app: "tasks", model: tasks)
                Section {
                    NavigationLink {
                        AccountView(
                            account: tasks.account,
                            info: tasks.info,
                            warning: signOutWarning(unsent: tasks.unsent, kept: "tasks"),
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
            .fileExporter(
                isPresented: Binding(get: { export != nil }, set: { if !$0 { export = nil } }),
                document: export,
                contentType: .json,
                defaultFilename: "mytasks-\(Date().formatted(.iso8601.year().month().day()))"
            ) { result in
                switch result {
                case .success: finished("Exported \(howManyTasks(tasks.exportCount)). The file is not encrypted: keep it somewhere safe.")
                case let .failure(error) where (error as? CocoaError)?.code == .userCancelled: break
                case let .failure(error): finished("The export could not be saved (\(error.localizedDescription)).")
                }
            }
        }
    }

    private func finished(_ text: String) {
        withAnimation { done = text }
    }
}

private struct JsonFile: FileDocument {
    static let readableContentTypes = [UTType.json]
    let data: Data

    init(data: Data) {
        self.data = data
    }

    init(configuration: ReadConfiguration) throws {
        data = configuration.file.regularFileContents ?? Data()
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

/// The deleted tasks. They stay until the bin is emptied, which is the only
/// thing in the app that deletes for good.
struct TaskBinView: View {
    @ObservedObject var tasks: TasksModel
    @State private var confirming = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                Section {
                    ForEach(tasks.bin, id: \.id) { task in
                        HStack {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(task.title)
                                if !task.repeatText.isEmpty {
                                    Text(task.repeatText).font(.subheadline).foregroundStyle(.secondary)
                                }
                            }
                            Spacer()
                            Button("Restore") { tasks.restore(task.id) }
                                .buttonStyle(.bordered)
                        }
                    }
                } footer: {
                    Text(tasks.bin.isEmpty ? "The bin is empty." : "Tasks stay here until you empty the bin. One whose list is gone comes back to the inbox.")
                }
            }
            .navigationTitle("Bin")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .destructiveAction) {
                    Button("Empty bin", role: .destructive) { confirming = true }
                        .disabled(tasks.bin.isEmpty)
                }
            }
            .confirmationDialog("Delete \(howManyTasks(tasks.bin.count)) for good?", isPresented: $confirming, titleVisibility: .visible) {
                Button("Empty bin", role: .destructive) {
                    tasks.emptyBin()
                    dismiss()
                }
            } message: {
                Text("This cannot be undone.")
            }
        }
    }
}
