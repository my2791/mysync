import MysyncCore
import SwiftUI

struct NoteListView: View {
    @ObservedObject var notes: NotesModel
    let signOut: () -> Void
    @State private var showSettings = false
    @State private var open: [String] = []
    @State private var showBin = false
    /// Only the notes with this tag are listed.
    @State private var tagFilter: String?
    /// Only the notes this saved view finds are listed.
    @State private var viewId: String?
    /// A search from the builder, not saved.
    @State private var search: String?
    /// What is typed in the search field: looked for anywhere in a note.
    @State private var typed = ""
    @State private var builder: Builder?
    /// Choosing several notes: whether that is going on, and which are chosen.
    @State private var editMode = EditMode.inactive
    @State private var picked = Set<String>()
    @State private var addingTag = false
    @State private var removingTag = false
    @State private var newTag = ""
    @Environment(\.horizontalSizeClass) private var width

    /// On a wide screen the list and the open note are side by side.
    private var sideBySide: Bool { width == .regular }

    private var selecting: Bool { editMode == .active }

    /// The search form, opened for a new search or for a view.
    private struct Builder: Identifiable {
        let id = UUID()
        var view: SavedView?
        var start: String?
    }

    private var view: SavedView? { notes.views.first { $0.id == viewId } }

    /// The search in force, as the core reads it.
    private var query: String? {
        let words = typed.trimmingCharacters(in: .whitespaces)
        if !words.isEmpty { return QueryNode.group([.condition(words)]).json }
        return search ?? view?.queryJson
    }

    private var shown: [Note] {
        if let query {
            let found = notes.matching(query)
            return notes.notes.filter { found.contains($0.id) }
        }
        guard let tagFilter else { return notes.notes }
        return notes.notes.filter { $0.tags.contains(tagFilter) }
    }

    private var title: String {
        if search != nil { return "Search" }
        return view?.name ?? tagFilter.map { "#\($0)" } ?? "Notes"
    }

    private func choose(tag: String? = nil, view: String? = nil, search: String? = nil) {
        withAnimation { (tagFilter, viewId, self.search) = (tag, view, search) }
    }

    var body: some View {
        Group {
            if sideBySide {
                NavigationSplitView {
                    list.navigationSplitViewColumnWidth(min: 300, ideal: 360, max: 440)
                } detail: {
                    // The first open note fills the column; a link followed from it goes on top.
                    NavigationStack(path: Binding(get: { Array(open.dropFirst()) }, set: { open = Array(open.prefix(1)) + $0 })) {
                        Group {
                            if let id = open.first {
                                editor(id).id(id)
                            } else {
                                EmptyState(systemImage: "note.text", title: "No note open.", hint: "Choose a note from the list, or write a new one.")
                            }
                        }
                        .navigationDestination(for: String.self, destination: editor)
                    }
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $open) {
                    list.navigationDestination(for: String.self, destination: editor)
                }
            }
        }
        .onReceive(notes.$tags) { tags in
            // The last note with the chosen tag is gone, and so is the tag.
            if let tagFilter, !tags.contains(where: { $0.tag == tagFilter }) { self.tagFilter = nil }
        }
        .onReceive(notes.$views) { views in
            if let viewId, !views.contains(where: { $0.id == viewId }) { self.viewId = nil }
        }
        .alert("Add a tag to \(howMany(picked.count))", isPresented: $addingTag) {
            TextField("Tag", text: $newTag)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            Button("Add tag") {
                let tag = cleanTag(text: newTag)
                newTag = ""
                if tag.isEmpty { return }
                let changed = notes.tagAll(Array(picked), tag: tag, add: true)
                stopSelecting()
                notes.say("#\(tag) added to \(howMany(changed)).")
            }
            Button("Cancel", role: .cancel) { newTag = "" }
        }
        .confirmationDialog("Remove a tag from \(howMany(picked.count))", isPresented: $removingTag, titleVisibility: .visible) {
            ForEach(pickedTags, id: \.self) { tag in
                Button("#\(tag)") {
                    let changed = notes.tagAll(Array(picked), tag: tag, add: false)
                    stopSelecting()
                    notes.say("#\(tag) removed from \(howMany(changed)).")
                }
            }
        }
        .sheet(isPresented: $showBin) { BinView(notes: notes) }
        .sheet(item: $builder) { builder in
            SearchView(notes: notes, editing: builder.view, start: builder.start) { query, saved in
                if let query { choose(search: query) } else { choose(view: saved) }
            }
        }
        .sheet(isPresented: $showSettings) { SettingsView(notes: notes, signOut: signOut) }
        .alert("Sync", isPresented: Binding(get: { notes.notice != nil }, set: { if !$0 { notes.notice = nil } })) {
            Button("OK") {}
        } message: {
            Text(notes.notice ?? "")
        }
    }

    /// One open note. Deleted, it leaves the screen along with what was opened from it.
    private func editor(_ id: String) -> some View {
        NoteEditorView(notes: notes, id: id, close: {
            if let at = open.firstIndex(of: id) { open.removeSubrange(at...) }
        }) { open.append($0) }
    }

    /// The notes, with what filters them and what can be done with them.
    private var list: some View {
        let shown = shown
        return List(selection: $picked) {
                if !selecting && (!notes.tags.isEmpty || !notes.bin.isEmpty || !notes.views.isEmpty || search != nil) {
                    filters
                        .listRowInsets(EdgeInsets())
                        .listRowSeparator(.hidden)
                }
                ForEach(shown, id: \.id) { note in
                    Group {
                        // Beside the note the row needs no arrow; it shows which one is open.
                        if sideBySide { NoteRow(note: note) } else { NavigationLink(value: note.id) { NoteRow(note: note) } }
                    }
                    .listRowBackground(sideBySide && !selecting && open.first == note.id ? Color.mysync.opacity(0.14) : nil)
                        .swipeActions {
                            Button(role: .destructive) { notes.trash(note.id) } label: {
                                Label("Delete", systemImage: "trash")
                            }
                        }
                }
            }
            .listStyle(.plain)
            .environment(\.editMode, $editMode)
            // A list that can select treats a tap as selecting, also when
            // nothing is being selected: there, a tap opens the note.
            .onChange(of: picked) { now in
                if !selecting, let id = now.first {
                    picked = []
                    open = [id]
                }
            }
            .animation(.default, value: shown.map(\.id))
            .overlay {
                if shown.isEmpty {
                    if notes.notes.isEmpty && notes.fetching {
                        ProgressView("Fetching your notes…")
                    } else if notes.notes.isEmpty {
                        EmptyState(systemImage: "note.text", title: "No notes yet.", hint: "Tap the pencil to write the first one.")
                    } else {
                        EmptyState(systemImage: "magnifyingglass", title: "No note matches.")
                    }
                }
            }
            .safeAreaInset(edge: .bottom) {
                // Beside an open note, that note's screen already says how the sync stands.
                if selecting { selectBar(shown) } else if !sideBySide || open.isEmpty { SyncStatus(notes: notes) }
            }
            .navigationTitle(selecting ? "\(picked.count) selected" : title)
            .navigationBarTitleDisplayMode(selecting ? .inline : .automatic)
            .searchable(text: $typed, prompt: "Search")
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .toolbar {
                if selecting {
                    ToolbarItem(placement: .navigationBarLeading) {
                        Button("Done") { stopSelecting() }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        let all = picked.count == shown.count
                        Button(all ? "None" : "All") { picked = all ? [] : Set(shown.map(\.id)) }
                    }
                } else {
                    ToolbarItem(placement: .navigationBarLeading) {
                        Button { showSettings = true } label: {
                            Label("Settings", systemImage: "gearshape")
                        }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Menu {
                            Button { builder = Builder(start: search) } label: {
                                Label("Search with conditions", systemImage: "line.3.horizontal.decrease.circle")
                            }
                            Button { withAnimation { editMode = .active } } label: {
                                Label("Select notes", systemImage: "checkmark.circle")
                            }
                            .disabled(shown.isEmpty)
                        } label: {
                            Label("More", systemImage: "ellipsis.circle")
                        }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            // As on the web: a note made while a tag is chosen gets that tag.
                            if let id = notes.create(tags: tagFilter.map { [$0] } ?? []) { open = [id] }
                        } label: {
                            Label("New note", systemImage: "square.and.pencil")
                        }
                        .keyboardShortcut("n", modifiers: .command)
                    }
                }
            }
    }

    /// The tags the chosen notes carry.
    private var pickedTags: [String] {
        Set(notes.notes.filter { picked.contains($0.id) }.flatMap(\.tags)).sorted()
    }

    private func stopSelecting() {
        withAnimation {
            editMode = .inactive
            picked = []
        }
    }

    /// What can be done with the chosen notes.
    private func selectBar(_ shown: [Note]) -> some View {
        HStack {
            Button(role: .destructive) {
                let count = notes.trashAll(Array(picked))
                stopSelecting()
                notes.say("\(howMany(count)) moved to the bin.")
            } label: {
                Label("Delete", systemImage: "trash")
            }
            Spacer()
            Button { addingTag = true } label: { Label("Add tag", systemImage: "tag") }
            Spacer()
            Button {
                if pickedTags.isEmpty { notes.say("The selected notes have no tags.") } else { removingTag = true }
            } label: {
                Label("Remove tag", systemImage: "tag.slash")
            }
        }
        .labelStyle(.titleAndIcon)
        .font(.subheadline.weight(.medium))
        .disabled(picked.isEmpty)
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
        .background(.regularMaterial, in: Capsule())
        .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
    }

    /// All notes, each tag, and the bin, side by side.
    private var filters: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                if let search {
                    Button { choose() } label: {
                        TagChip(text: (try? describeQuery(queryJson: search).description) ?? "Search", systemImage: "xmark", selected: true)
                    }
                }
                Button { choose() } label: {
                    TagChip(text: "All notes  \(notes.notes.count)", selected: tagFilter == nil && viewId == nil && search == nil)
                }
                ForEach(notes.views, id: \.id) { each in
                    Button { choose(view: viewId == each.id ? nil : each.id) } label: {
                        TagChip(text: "\(each.name)  \(each.count)", systemImage: "bookmark", selected: viewId == each.id)
                    }
                    .contextMenu {
                        Text(each.description)
                        Button { builder = Builder(view: each) } label: { Label("Edit view", systemImage: "pencil") }
                    }
                }
                ForEach(notes.tags, id: \.tag) { each in
                    Button { choose(tag: tagFilter == each.tag ? nil : each.tag) } label: {
                        TagChip(text: "#\(each.tag)  \(each.count)", selected: tagFilter == each.tag)
                    }
                }
                if !notes.bin.isEmpty {
                    Button { showBin = true } label: {
                        TagChip(text: "Bin  \(notes.bin.count)", systemImage: "trash")
                    }
                }
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
        }
    }
}

/// The sync in a few words, floating over the bottom of the list; gone when
/// all is saved. An open note has a sign in its toolbar instead.
struct SyncStatus: View {
    @ObservedObject var notes: NotesModel

    var body: some View {
        if let status = notes.said ?? notes.status {
            StatusCapsule(text: status, systemImage: notes.said == nil ? notes.syncIcon : "checkmark.circle")
                .padding(.bottom, 8)
                .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }
}

/// A few words that float over a screen.
struct StatusCapsule: View {
    let text: String
    let systemImage: String

    var body: some View {
        Label(text, systemImage: systemImage)
            .font(.footnote.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(.regularMaterial, in: Capsule())
            .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
    }
}

extension NotesModel {
    /// The sign for a sync that is not done: on its way, or what keeps it.
    var syncIcon: String {
        switch connection {
        case .ok: return "arrow.triangle.2.circlepath"
        case .offline: return "wifi.slash"
        case .problem: return "exclamationmark.triangle"
        }
    }
}

struct NoteRow: View {
    let note: Note

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .firstTextBaseline) {
                Text(note.title)
                    .font(.headline)
                    .foregroundStyle(note.untitled ? .secondary : .primary)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Text(when(note.updatedAt))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if !note.preview.isEmpty {
                Text(note.preview)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            if note.conflictOf != nil || !note.tags.isEmpty {
                HStack(spacing: 6) {
                    if note.conflictOf != nil {
                        Label("Conflict copy", systemImage: "arrow.triangle.branch")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.orange)
                    }
                    Text(note.tags.map { "#\($0)" }.joined(separator: "  "))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.mysync)
                        .lineLimit(1)
                }
            }
        }
        .padding(.vertical, 4)
    }
}
