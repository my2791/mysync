import MysyncCore
import QuickLook
import SwiftUI
import UniformTypeIdentifiers

struct FileHomeView: View {
    @ObservedObject var files: FilesModel
    let signOut: () -> Void
    @State private var parent = ""
    @State private var bin = false
    @State private var query = ""
    @State private var importing = false
    @State private var importingFolder = false
    @State private var download: LibraryItem?
    @State private var opening: LibraryItem?
    @State private var preview: FilePreview?
    @State private var naming = false
    @State private var editing: LibraryItem?
    @State private var name = ""
    @State private var deleting: LibraryItem?
    @State private var emptying = false
    @State private var leaving = false
    @State private var showingAccount = false

    private var visible: [LibraryItem] {
        files.items.filter { item in
            let f = item.fields
            return bin == (f.trashed != nil) &&
                (query.isEmpty ? (bin || f.parent == parent) : f.name.localizedCaseInsensitiveContains(query))
        }
    }

    var body: some View {
        NavigationStack {
            let rows = visible
            List {
                if let status = files.status { Text(status).font(.caption) }
                if let problem = files.providerProblem { Text(problem).font(.caption) }
                if let progress = files.folderProgress {
                    importReport(progress)
                }
                if files.importPaused && !files.busy {
                    Section("Import paused") {
                        Button("Resume import") { Task { await files.retryImport() } }
                        Button("Cancel import", role: .destructive) { files.cancelImport() }
                    }
                }
                if files.busy && !files.importing && opening == nil { ProgressView(value: files.progress) }
                if bin || !parent.isEmpty {
                    Button("All files") { parent = ""; bin = false; query = "" }
                }
                ForEach(rows) { item in row(item) }
                if rows.isEmpty { Text("No files here").foregroundStyle(.secondary) }
            }
            .safeAreaInset(edge: .bottom) {
                if let opening {
                    HStack {
                        ProgressView("Opening " + opening.fields.name, value: files.progress)
                            .lineLimit(1)
                        Button("Cancel", role: .cancel) { self.opening = nil }
                    }
                    .padding()
                    .background(.regularMaterial)
                }
            }
            .onAppear { files.restoreImport() }
            .task(id: opening?.id) {
                if let opening { await openPreview(opening) }
            }
            .quickLookPreview(Binding(
                get: { preview?.url },
                set: { if $0 == nil { preview = nil } }
            ))
            .searchable(text: $query)
            .navigationTitle(bin ? "Recycle bin" : files.items.first(where: { $0.id == parent })?.fields.name ?? "myfiles")
            .toolbar {
                ToolbarItem(placement: .navigationBarTrailing) {
                    Menu {
                        if !bin {
                            Button("Upload") { download = nil; importing = true }
                            Button("Import folder") { importingFolder = true }.disabled(files.importPaused)
                            Button("New folder") { editing = nil; name = ""; naming = true }
                            Button("Recycle bin") { bin = true; query = "" }
                        } else if files.items.contains(where: { $0.fields.trashed != nil }) {
                            Button("Empty bin", role: .destructive) { emptying = true }
                        }
                        Button("Sync now") { files.syncNow() }
                        Button("Account") { showingAccount = true }
                        Button("Sign out", role: .destructive) { leaving = true }
                    } label: { Image(systemName: "ellipsis.circle") }
                    .disabled(files.busy)
                }
            }
            .navigationDestination(isPresented: $showingAccount) {
                AccountView(
                    account: files.account, info: files.info,
                    warning: signOutWarning(unsent: files.unsent, kept: "files"), signOut: signOut
                )
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: download == nil ? [.data] : [.folder],
                          allowsMultipleSelection: download == nil) { result in
                switch result {
                case .success(let urls):
                    if let download, let folder = urls.first {
                        Task {
                            do { try await files.download(download, to: folder) }
                            catch { files.failure = words(error) }
                        }
                    } else {
                        Task { await files.upload(urls, parent: parent) }
                    }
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
            .alert(editing == nil ? "New folder" : "Rename", isPresented: $naming) {
                TextField("Name", text: $name)
                Button("Cancel", role: .cancel) {}
                Button("Save") {
                    if let editing { files.save(editing.id, ["name": name]) }
                    else { files.save("", ["name": name, "folder": true, "parent": parent]) }
                }
            }
            .alert("Delete permanently?", isPresented: Binding(
                get: { deleting != nil }, set: { if !$0 { deleting = nil } }
            ), presenting: deleting) { item in
                Button("Delete permanently", role: .destructive) { files.deleteBinned(item) }
                Button("Cancel", role: .cancel) {}
            } message: { item in
                Text(item.fields.folder
                     ? "Delete “\(item.fields.name)” and the contents moved to the bin with it? This cannot be undone."
                     : "Delete “\(item.fields.name)”? This cannot be undone.")
            }
            .alert("Empty bin?", isPresented: $emptying) {
                Button("Empty bin", role: .destructive) { files.emptyBin() }
                Button("Cancel", role: .cancel) {}
            } message: { Text("Permanently delete all files and folders in the bin, including items outside this search. This cannot be undone.") }
            .alert("Sign out?", isPresented: $leaving) {
                Button("Sign out", role: .destructive, action: signOut)
                Button("Cancel", role: .cancel) {}
            } message: { Text("This removes the myfiles location from Apple Files. Finish any copies first. Unsynced changes on this device will be lost.") }
            .alert("myfiles", isPresented: Binding(get: { files.failure != nil }, set: { if !$0 { files.failure = nil } })) {
                Button("OK") { files.failure = nil }
            } message: { Text(files.failure ?? "") }
        }
    }

    @MainActor
    private func openPreview(_ item: LibraryItem) async {
        defer { if !Task.isCancelled { opening = nil } }
        do {
            let copy = try FilePreview()
            let url = try await files.download(item, to: copy.folder, forPreview: true)
            guard !Task.isCancelled, opening?.id == item.id else { return }
            guard QLPreviewController.canPreview(url as NSURL) else {
                files.failure = "No preview available. Touch and hold the file and choose Export to open it in another app."
                return
            }
            copy.url = url
            preview = copy
        } catch {
            if !Task.isCancelled { files.failure = words(error) }
        }
    }

    private func importReport(_ progress: FolderImport.Progress) -> some View {
        Section("Folder import") {
            Text("\(progress.files) files copied, \(progress.folders) folders created")
            if !progress.current.isEmpty {
                if progress.scanning {
                    ProgressView("Scanning · \(progress.total) files found")
                } else {
                    ProgressView(value: progress.fraction(currentFile: files.progress)) {
                        Text("File \(progress.processed + 1) of \(progress.total)")
                    }
                    if let total = progress.totalBytes, total > 0 {
                        let remaining = total - progress.processedBytes - Int64(Double(progress.currentBytes) * files.progress)
                        let left = ByteCountFormatter.string(fromByteCount: remaining, countStyle: .file)
                        let size = ByteCountFormatter.string(fromByteCount: total, countStyle: .file)
                        Text("\(left) remaining of \(size)").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Text(progress.current).font(.caption).foregroundStyle(.secondary).lineLimit(2)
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
                if files.importPaused {
                    ProgressView("Pausing…")
                } else {
                    if progress.current.isEmpty { ProgressView("Syncing…") }
                    Button("Pause import") { files.pauseImport() }
                }
                Button("Cancel import", role: .destructive) { files.cancelImport() }
            } else if !files.busy && !files.importPaused {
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
            if bin {
                let original = files.items.first { $0.id == f.parent && $0.fields.folder && $0.fields.trashed == nil }
                files.save(item.id, ["trashed": NSNull(), "parent": original?.id ?? ""])
            } else if f.folder { parent = item.id; query = "" }
            else { opening = item }
        } label: {
            Label(f.name, systemImage: bin ? "arrow.uturn.backward" : f.folder ? "folder" : "doc")
            if let data = f.data { Text(ByteCountFormatter.string(fromByteCount: Int64(data.size), countStyle: .file)).font(.caption) }
            if f.favorite == true { Image(systemName: "star.fill") }
        }
        .disabled(files.busy)
        .contextMenu {
            if bin && !files.busy {
                Button("Delete permanently", role: .destructive) { deleting = item }
            } else if !files.busy {
                if !f.folder {
                    Button("Export…") { download = item; importing = true }
                }
                Button("Rename") { editing = item; name = f.name; naming = true }
                Button(f.favorite == true ? "Remove favorite" : "Add favorite") {
                    files.save(item.id, ["favorite": f.favorite != true])
                }
                Button("Move to bin", role: .destructive) {
                    files.save(item.id, ["trashed": Int64(Date().timeIntervalSince1970 * 1000)])
                }
            }
        }
    }
}

/// Own the directory through download and presentation. Each window can
/// independently preview a file with the same name.
final class FilePreview {
    static let root = FileManager.default.temporaryDirectory.appendingPathComponent("myfiles-previews", isDirectory: true)
    let folder = FilePreview.root.appendingPathComponent(UUID().uuidString, isDirectory: true)
    var url: URL?

    init() throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    deinit {
        try? FileManager.default.removeItem(at: folder)
    }
}
