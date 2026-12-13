import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

/// How typing behaves, backups, and the way to the account.
struct SettingsView: View {
    @ObservedObject var notes: NotesModel
    let signOut: () -> Void

    /// What was just done on one of the screens below.
    @State private var done = ""
    /// The copy of all notes about to be saved, while the system asks where.
    @State private var export: ZipFile?
    @State private var choosingBackup = false
    /// A backup that has been read, while the screen says what is in it.
    @State private var found: FoundBackup?
    @State private var importProblem: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                if !done.isEmpty {
                    Section {
                        Label(done, systemImage: "checkmark.circle.fill")
                            .foregroundStyle(Color.mysync)
                    }
                }
                Section {
                    Toggle("Spelling and autocorrect", isOn: Binding(
                        get: { notes.settings.typingAssistance },
                        set: { notes.setTypingAssistance($0) }
                    ))
                } header: {
                    Text("Typing")
                } footer: {
                    Text("Let the keyboard check spelling, correct and capitalise while you type. Applies to all your devices.")
                }
                Section {
                    Button {
                        export = ZipFile(data: notes.exportZip())
                    } label: {
                        Label("Export all notes", systemImage: "square.and.arrow.up")
                    }
                    Button { choosingBackup = true } label: {
                        Label("Import notes", systemImage: "square.and.arrow.down")
                    }
                    // On the row, not the form: the form already has the sheet that saves the export.
                    .fileImporter(isPresented: $choosingBackup, allowedContentTypes: [.zip, .plainText, .json]) { result in
                        if case let .success(url) = result { read(url) }
                    }
                } header: {
                    Text("Backup")
                } footer: {
                    Text("The unencrypted ZIP includes Markdown notes, saved searches and your synced typing preference. Choose a mysync Markdown ZIP or a decrypted Standard Notes backup to import.")
                }
                Section {
                    NavigationLink {
                        AccountView(
                            account: notes.account,
                            info: notes.info,
                            warning: signOutWarning(unsent: notes.unsent, kept: "notes"),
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
                contentType: .zip,
                defaultFilename: "mysync-notes-\(Date().formatted(.iso8601.year().month().day()))"
            ) { result in
                switch result {
                case .success: finished("Exported \(howMany(notes.notes.count)). The file is not encrypted: keep it somewhere safe.")
                case let .failure(error) where (error as? CocoaError)?.code == .userCancelled: break
                case let .failure(error): finished("The export could not be saved (\(error.localizedDescription)).")
                }
            }
            .sheet(item: $found) { found in
                ImportView(summary: found.summary) {
                    let added = notes.importNotes(found.backup)
                    finished(added == 1 ? "Imported 1 item." : "Imported \(added) items.")
                }
            }
            .alert("Import", isPresented: Binding(get: { importProblem != nil }, set: { if !$0 { importProblem = nil } })) {
                Button("OK") {}
            } message: {
                Text(importProblem ?? "")
            }
        }
    }

    /// Reads the chosen file; what it holds and what would come of it is the core's to say.
    private func read(_ url: URL) {
        Task {
            do {
                let backup = try await Task.detached {
                    // A file from the Files app is only readable between these two calls.
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    return try readBackup(file: Data(contentsOf: url), now: now())
                }.value
                found = FoundBackup(backup: backup, summary: notes.importSummary(backup))
            } catch {
                importProblem = words(error)
            }
        }
    }

    private func finished(_ text: String) {
        withAnimation { done = text }
    }
}

private struct FoundBackup: Identifiable {
    let id = UUID()
    let backup: Backup
    let summary: ImportSummary
}

/// Says what is in a backup, and imports it once that is confirmed.
private struct ImportView: View {
    let summary: ImportSummary
    let confirm: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(summary.headline).font(.headline)
                    ForEach(summary.facts, id: \.self) { fact in
                        Label(fact, systemImage: "info.circle")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                } footer: {
                    Text("Titles, tags, dates and links between notes are kept. Existing notes are left unchanged.")
                }
                Section {
                    FormButton(title: summary.action, busy: false) {
                        confirm()
                        dismiss()
                    }
                    .disabled(summary.fresh == 0)
                }
            }
            .navigationTitle("Import notes")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// A zip as the system's "save to" sheet takes it.
private struct ZipFile: FileDocument {
    static let readableContentTypes = [UTType.zip]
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
