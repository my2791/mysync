import MysyncCore
import SwiftUI
import UniformTypeIdentifiers

struct AppTransfer: View {
    let app: String
    let model: SyncedModel
    @State private var picking = false
    @State private var exporting = false
    @State private var writing = false
    @State private var incoming: Data?
    @State private var document: ProtectedDocument?
    @State private var password = ""
    @State private var confirmation = ""
    @State private var parsed: AppFile?
    @State private var preview: ImportSummary?
    @State private var message = ""
    @State private var busy = false

    private var encrypted: Bool { app != "tasks" }

    var body: some View {
        Section {
            if let preview, let parsed {
                Text(preview.headline)
                ForEach(preview.facts, id: \.self) { Text($0) }
                Button(preview.action) {
                    do {
                        let added = try model.replica.importAppFile(file: parsed)
                        if added > 0 { model.stored() }
                        clear()
                        message = added == 1 ? "Imported 1 item." : "Imported \(added) items."
                    } catch { message = words(error) }
                }.disabled(preview.fresh == 0)
                Button("Cancel") { clear() }
            } else if exporting || incoming != nil {
                if encrypted {
                    SecureField("File password", text: $password)
                    if exporting {
                        SecureField("Repeat file password", text: $confirmation)
                        Text("Use a separate password. It cannot be recovered. Only active entries are included.")
                    }
                }
                Button(exporting ? "Save encrypted file" : "Preview import") {
                    Task { await prepare() }
                }.disabled(busy)
                Button("Cancel") { clear() }.disabled(busy)
            } else {
                Button(encrypted ? "Import encrypted file" : "Import tasks from JSON") { picking = true }
                    .fileImporter(isPresented: $picking, allowedContentTypes: encrypted ? [.data] : [.json]) { result in
                        do {
                            let url = try result.get()
                            let access = url.startAccessingSecurityScopedResource()
                            defer { if access { url.stopAccessingSecurityScopedResource() } }
                            incoming = try Data(contentsOf: url)
                            message = ""
                        } catch { message = words(error) }
                    }
                if encrypted {
                    Button("Export encrypted file") { clear(); exporting = true }
                }
            }
            if !message.isEmpty { Text(message) }
        } header: {
            Text(encrypted ? "Encrypted \(app) file" : "Import tasks")
        } footer: {
            if app == "vault" {
                Text("Includes passkeys, passwords, one-time code secrets, cards, identities, secure notes and SSH keys. Anyone with the file and password can use these credentials.")
            } else if app == "repos" {
                Text("Includes provider accounts and access tokens. Git repositories stay with their providers.")
            } else {
                Text("Choose a mytasks JSON export. Existing tasks and lists stay unchanged.")
            }
        }
        .fileExporter(isPresented: $writing, document: document, contentType: .data,
                      defaultFilename: "mysync-\(app).mysync") { result in
            document = nil
            if case let .failure(error) = result { message = words(error) }
        }
    }

    private func clear() {
        password = ""
        confirmation = ""
        incoming = nil
        parsed = nil
        preview = nil
        message = ""
        exporting = false
    }

    private func prepare() async {
        busy = true
        defer { busy = false }
        let replica = model.replica
        let (appName, secret, repeated) = (app, password, confirmation)
        do {
            if let bytes = incoming {
                let file = try await Task.detached {
                    try readAppFile(app: appName, file: bytes, password: secret, now: now())
                }.value
                let summary = try replica.appFileSummary(file: file)
                clear()
                parsed = file
                preview = summary
            } else {
                let data = try await Task.detached {
                    try replica.exportProtected(app: appName, password: secret, repeatPassword: repeated)
                }.value
                clear()
                document = ProtectedDocument(bytes: data)
                writing = true
            }
        } catch { message = words(error) }
    }
}

private struct ProtectedDocument: FileDocument {
    static let readableContentTypes = [UTType.data]
    let bytes: Data
    init(bytes: Data) { self.bytes = bytes }
    init(configuration: ReadConfiguration) throws { bytes = configuration.file.regularFileContents ?? Data() }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: bytes) }
}
