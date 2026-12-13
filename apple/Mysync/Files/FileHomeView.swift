import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

private struct ExportFile: FileDocument {
    static var readableContentTypes: [UTType] { [.data] }
    let bytes: Data
    init(bytes: Data) { self.bytes = bytes }
    init(configuration: ReadConfiguration) throws { bytes = configuration.file.regularFileContents ?? Data() }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: bytes)
    }
}

struct FileHomeView: View {
    @ObservedObject var files: FilesModel
    let signOut: () -> Void
    @State private var parent = ""
    @State private var bin = false
    @State private var query = ""
    @State private var importing = false
    @State private var importingFolder = false
    @State private var exporting = false
    @State private var document: ExportFile?
    @State private var filename = ""
    @State private var naming = false
    @State private var editing: LibraryItem?
    @State private var name = ""
    @State private var leaving = false

    private var visible: [LibraryItem] {
        files.items.filter { item in
            let f = item.fields
            return bin == (f.trashed != nil) &&
                (query.isEmpty ? (bin || f.parent == parent) : f.name.localizedCaseInsensitiveContains(query))
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if let status = files.status { Text(status).font(.caption) }
                if let progress = files.folderProgress {
                    importReport(progress)
                }
                if files.busy && files.folderProgress?.current.isEmpty != false { ProgressView() }
                if bin || !parent.isEmpty {
                    Button("All files") { parent = ""; bin = false; query = "" }
                }
                ForEach(visible) { item in row(item) }
                if visible.isEmpty { Text("No files here").foregroundStyle(.secondary) }
            }
            .searchable(text: $query)
            .navigationTitle(bin ? "Recycle bin" : files.items.first(where: { $0.id == parent })?.fields.name ?? "myfiles")
            .toolbar {
                ToolbarItem(placement: .navigationBarTrailing) {
                    Menu {
                        if !bin {
                            Button("Upload") { importing = true }
                            Button("Import folder") { importingFolder = true }
                            Button("New folder") { editing = nil; name = ""; naming = true }
                            Button("Recycle bin") { bin = true; query = "" }
                        }
                        Button("Sync now") { files.syncSoon(after: 0) }
                        Button("Sign out", role: .destructive) { leaving = true }
                    } label: { Image(systemName: "ellipsis.circle") }
                    .disabled(files.busy)
                }
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: [.data]) { result in
                switch result {
                case .success(let url): Task { await files.upload(url, parent: parent) }
                case .failure(let error): files.failure = words(error)
                }
            }
            // On a view of its own: one view presents only one importer.
            .background {
                Color.clear.fileImporter(isPresented: $importingFolder, allowedContentTypes: [.folder]) { result in
                    switch result {
                    case .success(let url): Task { await files.importFolder(url, parent: parent) }
                    case .failure(let error): files.failure = words(error)
                    }
                }
            }
            .fileExporter(isPresented: $exporting, document: document, contentType: .data, defaultFilename: filename) { result in
                document = nil
                if case .failure(let error) = result { files.failure = words(error) }
            }
            .alert(editing == nil ? "New folder" : "Rename", isPresented: $naming) {
                TextField("Name", text: $name)
                Button("Cancel", role: .cancel) {}
                Button("Save") {
                    if let editing { files.save(editing.id, ["name": name]) }
                    else { files.save("", ["name": name, "folder": true, "parent": parent]) }
                }
            }
            .alert("Sign out?", isPresented: $leaving) {
                Button("Sign out", role: .destructive, action: signOut)
                Button("Cancel", role: .cancel) {}
            } message: { Text("Unsynced changes on this device will be lost.") }
            .alert("myfiles", isPresented: Binding(get: { files.failure != nil }, set: { if !$0 { files.failure = nil } })) {
                Button("OK") { files.failure = nil }
            } message: { Text(files.failure ?? "") }
        }
    }

    private func importReport(_ progress: FolderImport.Progress) -> some View {
        Section("Folder import") {
            Text("\(progress.files) files copied, \(progress.folders) folders created")
            if !progress.current.isEmpty {
                ProgressView { Text(progress.current) }
            }
            if !progress.failed.isEmpty {
                DisclosureGroup("Failed (\(progress.failed.count))") {
                    ForEach(progress.failed.indices, id: \.self) { Text(progress.failed[$0]) }
                }
            }
            if !progress.skipped.isEmpty {
                DisclosureGroup("Skipped (\(progress.skipped.count))") {
                    ForEach(progress.skipped.indices, id: \.self) { Text(progress.skipped[$0]) }
                }
            }
            if files.importing {
                Button("Cancel import", role: .destructive) { files.cancelImport() }
            } else if !files.busy {
                if !progress.failed.isEmpty {
                    Button("Retry import") { Task { await files.retryImport() } }
                }
                Button("Dismiss") { files.dismissImport() }
            }
        }
    }

    private func row(_ item: LibraryItem) -> some View {
        let f = item.fields
        return Button {
            if bin { files.save(item.id, ["trashed": NSNull(), "parent": ""]) }
            else if f.folder { parent = item.id; query = "" }
            else {
                Task {
                    do {
                        document = ExportFile(bytes: try await files.download(item))
                        filename = f.name
                        exporting = true
                    } catch { files.failure = words(error) }
                }
            }
        } label: {
            Label(f.name, systemImage: bin ? "arrow.uturn.backward" : f.folder ? "folder" : "doc")
            if f.favorite == true { Image(systemName: "star.fill") }
        }
        .disabled(files.busy)
        .contextMenu {
            if !bin && !files.busy {
                Button("Rename") { editing = item; name = f.name; naming = true }
                Button(f.favorite == true ? "Remove favorite" : "Add favorite") {
                    files.save(item.id, ["favorite": f.favorite != true])
                }
                if !files.items.contains(where: { $0.fields.parent == item.id && $0.fields.trashed == nil }) {
                    Button("Move to bin", role: .destructive) { files.save(item.id, ["trashed": Int64(Date().timeIntervalSince1970 * 1000)]) }
                }
            }
        }
    }
}
