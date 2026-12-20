import MysyncCore
import SwiftUI

/// Every version of a note the server has, newest first; any of them can be
/// looked at and brought back.
struct HistoryView: View {
    @ObservedObject var notes: NotesModel
    let id: String
    /// Called after a version was brought back.
    let restored: () -> Void

    @State private var versions: [NoteVersion]?
    @State private var problem = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if let versions, versions.isEmpty {
                    EmptyState(systemImage: "clock", title: "No history yet.", hint: "This note has not reached the server yet.")
                } else if let versions {
                    List(versions, id: \.rev) { version in
                        NavigationLink {
                            VersionView(notes: notes, version: version) { note in
                                notes.restore(id, to: note)
                                restored()
                                dismiss()
                            }
                        } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(Date(timeIntervalSince1970: Double(version.at) / 1000).formatted(date: .abbreviated, time: .shortened))
                                Text(version.what).font(.footnote).foregroundStyle(.secondary)
                            }
                            .padding(.vertical, 2)
                        }
                    }
                } else if problem.isEmpty {
                    ProgressView("Loading…")
                } else {
                    EmptyState(systemImage: "wifi.slash", title: "The history could not be loaded.", hint: problem)
                }
            }
            .navigationTitle("History")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .task {
            do {
                versions = try await notes.history(id)
            } catch {
                problem = words(error)
            }
        }
    }
}

/// One version: what the note was then.
private struct VersionView: View {
    @ObservedObject var notes: NotesModel
    let version: NoteVersion
    let restore: (Note) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let note = version.note {
                    Text(note.title)
                        .font(.title2.bold())
                        .foregroundStyle(note.untitled ? .secondary : .primary)
                    if !note.tags.isEmpty {
                        HStack(spacing: 6) {
                            ForEach(note.tags, id: \.self) { TagChip(text: "#\($0)") }
                        }
                    }
                    Text(shown(note.text))
                        .font(.callout.monospaced())
                        .textSelection(.enabled)
                } else {
                    Text(version.deleted ? "The note was deleted here." : "This version cannot be read.")
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
        }
        .navigationTitle(Date(timeIntervalSince1970: Double(version.at) / 1000).formatted(date: .abbreviated, time: .shortened))
        .navigationBarTitleDisplayMode(.inline)
        .safeAreaInset(edge: .bottom) {
            if let note = version.note {
                Button { restore(note) } label: {
                    Label("Restore this version", systemImage: "arrow.uturn.backward")
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                }
                .buttonStyle(.borderedProminent)
                .padding()
            }
        }
    }

    /// Links are shown by the current title of their note, as in the
    /// editor; a picture by its name.
    private func shown(_ text: String) -> String {
        let named = NotePicture.pattern.stringByReplacingMatches(in: text, range: NSRange(location: 0, length: (text as NSString).length), withTemplate: "[picture: $1]")
        var shown = named
        for match in NoteLink.pattern.matches(in: named, range: NSRange(location: 0, length: (named as NSString).length)).reversed() {
            guard let whole = Range(match.range, in: shown), let id = Range(match.range(at: 1), in: shown) else { continue }
            shown.replaceSubrange(whole, with: "[[\(notes.note(String(shown[id]))?.title ?? "deleted note")]]")
        }
        return shown
    }
}
