import SwiftUI
import UniformTypeIdentifiers

struct JsonFile: FileDocument {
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

/// Only ask the core for plaintext after the user confirms.
struct PlainJsonExport: View {
    let title: String
    let filename: String
    let warning: String
    let contents: () -> String

    @State private var confirming = false
    @State private var saving = false
    @State private var document: JsonFile?
    @State private var message = ""

    var body: some View {
        Section {
            Button { confirming = true } label: {
                Label(title, systemImage: "square.and.arrow.up")
            }
            .alert("Export without encryption?", isPresented: $confirming) {
                Button("Export", role: .destructive) {
                    message = ""
                    document = JsonFile(data: Data(contents().utf8))
                    saving = true
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(warning)
            }
            .fileExporter(isPresented: $saving, document: document, contentType: .json,
                          defaultFilename: "\(filename)-\(Date().formatted(.iso8601.year().month().day()))") { result in
                document = nil
                switch result {
                case .success: message = "Saved an unencrypted JSON file."
                case let .failure(error) where (error as? CocoaError)?.code == .userCancelled: break
                case let .failure(error): message = error.localizedDescription
                }
            }
            if !message.isEmpty { Text(message) }
        } footer: {
            Text(warning)
        }
    }
}
