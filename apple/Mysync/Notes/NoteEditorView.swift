import MysyncCore
import PhotosUI
import SwiftUI

/// One note: its title, its tags and its text, the Markdown shown as it is.
struct NoteEditorView: View {
    @ObservedObject var notes: NotesModel
    let id: String
    /// Takes this note off the screen: it was deleted, here or elsewhere.
    var close: () -> Void = {}
    /// Opens another note, on top of this one.
    var open: (String) -> Void = { _ in }

    // What the fields show. The replica is what counts: every keystroke is
    // written to it, and so to disk, in the same call that changes these.
    @State private var title = ""
    @State private var tags: [String] = []
    @State private var conflict = false
    @State private var showingHistory = false
    @State private var linkedFrom: [Note] = []
    @State private var addingTag = false
    @State private var newTag = ""
    @FocusState private var tagFocused: Bool
    @State private var find = NoteFind()
    /// What passes between the editor and this screen about pictures.
    @State private var adding = NotePictureRequests()
    @State private var choosingPictures = false
    @State private var chosen: [PhotosPickerItem] = []
    /// Where the pictures being chosen go: the editor's ticket for the place.
    @State private var choosingAt: Int?
    /// How much of the editor's foot is the sync's words, and a little room over them.
    @State private var covered: CGFloat = 0

    var body: some View {
        VStack(spacing: 0) {
            if conflict { conflictBanner }
            TextField("Title", text: Binding(get: { title }, set: { new in
                if new == title { return }
                title = new
                notes.edit(id, title: new)
            }), axis: .vertical)
            .autocorrectionDisabled(!notes.settings.typingAssistance)
            .textInputAutocapitalization(notes.settings.typingAssistance ? .sentences : .never)
            .font(.title2.bold())
            .padding(.horizontal)
            .padding(.top, 8)
            tagRow
            if !linkedFrom.isEmpty { backlinks }
            Divider()
            MarkdownTextView(text: { notes.notes.first { $0.id == id }?.text },
                             links: links, pictures: notes.pictures, adding: adding,
                             assistance: notes.settings.typingAssistance, find: find, covered: covered) { shown, new in
                notes.typed(id, shown: shown, typed: new)
            }
            // Not a safe area inset: the editor would only see that it got
            // shorter, as for the keyboard, and the end of the note would
            // be left behind the words that came up.
            .overlay(alignment: .bottom) {
                SyncStatus(notes: notes)
                    .background(GeometryReader { Color.clear.preference(key: CoveredHeight.self, value: $0.size.height) })
            }
            .onPreferenceChange(CoveredHeight.self) { [$covered] in $covered.wrappedValue = $0 > 0 ? $0 + 8 : 0 }
        }
        // Lines stay short enough to read on a wide screen.
        .frame(maxWidth: 780)
        .frame(maxWidth: .infinity)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button { find.show() } label: {
                    Label("Find in note", systemImage: "magnifyingglass")
                }
                Button { showingHistory = true } label: {
                    Label("History", systemImage: "clock.arrow.circlepath")
                }
                Button(role: .destructive) {
                    notes.trash(id)
                    close()
                } label: {
                    Label("Delete", systemImage: "trash")
                }
            }
        }
        .sheet(isPresented: $showingHistory) {
            HistoryView(notes: notes, id: id, restored: load)
        }
        .photosPicker(isPresented: $choosingPictures, selection: $chosen, maxSelectionCount: 8, matching: .images)
        .onChange(of: chosen) { items in
            if items.isEmpty { return }
            chosen = []
            let place = choosingAt
            Task {
                for item in items { await addPicture(try? await item.loadTransferable(type: Data.self), at: place) }
            }
        }
        .onAppear {
            load()
            // The place is taken when the picture is asked for: by the time
            // it has been sent, the cursor may be in another paragraph.
            adding.choose = {
                choosingAt = adding.place()
                choosingPictures = true
            }
            adding.add = { picture in
                let place = adding.place()
                Task { await addPicture(picture, at: place) }
            }
        }
        .onReceive(notes.changedBySync) { ids in
            if ids.contains(id) { load() }
        }
        .onReceive(notes.$notes) { _ in
            // Deleted, here or on another device.
            if notes.note(id)?.trashedAt != nil || notes.note(id) == nil { close() }
            linkedFrom = notes.linkingTo(id)
        }
    }

    /// Keeps a picture with this note and shows it at `place`, where the
    /// cursor was when it was asked for.
    private func addPicture(_ picture: Data?, at place: Int?) async {
        guard let picture else {
            notes.say("That picture could not be read.")
            return
        }
        notes.say("Adding the picture…")
        do {
            let markdown = try await notes.addPicture(picture, to: id)
            // The editor is gone when the note was closed meanwhile. The
            // picture is a file all the same, and that is said.
            if adding.insert(markdown, place) {
                notes.say("Picture added.")
            } else {
                notes.say("The note was closed before the picture arrived. It is in your files, attached to the note, but not in its text.")
            }
        } catch {
            notes.say(pictureProblem(error))
        }
    }

    /// The notes that link to this one; a tap opens them.
    private var backlinks: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                Text("Linked from").font(.footnote).foregroundStyle(.secondary)
                ForEach(linkedFrom, id: \.id) { other in
                    Button { open(other.id) } label: { TagChip(text: other.title, systemImage: "arrow.turn.up.left") }
                        .buttonStyle(.plain)
                }
            }
            .padding(.horizontal)
            .padding(.bottom, 10)
        }
    }

    /// How the editor reaches the other notes.
    private var links: NoteLinks {
        NoteLinks(
            targets: { notes.notes.filter { $0.id != id }.map { ($0.id, $0.untitled && !$0.preview.isEmpty ? String($0.preview.prefix(40)) : $0.title) } },
            title: { notes.note($0)?.title },
            create: { notes.create(title: $0) },
            open: { other in
                if let note = notes.note(other), note.trashedAt == nil {
                    open(other)
                } else {
                    notes.say("The note this link pointed to has been deleted.")
                }
            }
        )
    }

    /// The note's tags, each removable, and a way to add one.
    private var tagRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(tags, id: \.self) { tag in
                    Menu {
                        Button(role: .destructive) { setTags(tags.filter { $0 != tag }) } label: {
                            Label("Remove tag", systemImage: "minus.circle")
                        }
                    } label: {
                        TagChip(text: "#\(tag)")
                    }
                }
                if addingTag {
                    TextField("tag", text: $newTag)
                        .focused($tagFocused)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.done)
                        .font(.footnote.weight(.medium))
                        .frame(minWidth: 70)
                        .fixedSize()
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .overlay(Capsule().strokeBorder(Color.mysync.opacity(0.5)))
                        .onSubmit { addTag(newTag) }
                    // Tags already in use that fit what is typed so far.
                    ForEach(suggestions, id: \.self) { tag in
                        Button { addTag(tag) } label: { TagChip(text: "#\(tag)", systemImage: "plus") }
                            .buttonStyle(.plain)
                            .opacity(0.75)
                    }
                } else {
                    Button {
                        addingTag = true
                        tagFocused = true
                    } label: {
                        TagChip(text: tags.isEmpty ? "Add tag" : "Tag", systemImage: "plus")
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal)
            .padding(.vertical, 10)
        }
        .onChange(of: tagFocused) { focused in
            if !focused { addTag(newTag) }
        }
    }

    private var suggestions: [String] {
        let typed = cleanTag(text: newTag)
        return notes.tags.map(\.tag).filter { !tags.contains($0) && (typed.isEmpty || $0.hasPrefix(typed)) }.prefix(6).map { $0 }
    }

    private var conflictBanner: some View {
        Label {
            Text("**Conflict copy.** This note was changed on two devices at once and the changes could not be combined. This is the version from this device; the other note has the other one. Copy over what you want to keep, then delete this copy.")
                .font(.footnote)
        } icon: {
            Image(systemName: "arrow.triangle.branch")
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .foregroundStyle(.orange)
        .background(Color.orange.opacity(0.12))
    }

    /// Adds what was typed, in the form the core gives every tag.
    private func addTag(_ typed: String) {
        let tag = cleanTag(text: typed)
        newTag = ""
        addingTag = false
        if !tag.isEmpty && !tags.contains(tag) { setTags(tags + [tag]) }
    }

    private func setTags(_ new: [String]) {
        notes.setTags(id, new)
        tags = notes.note(id)?.tags ?? new
    }

    /// Shows the note as the replica has it; after a sync that is this
    /// device's edits combined with the other device's.
    private func load() {
        guard let note = notes.note(id) else { return }
        title = note.ownTitle
        tags = note.tags
        conflict = note.conflictOf != nil
        linkedFrom = notes.linkingTo(id)
    }
}

/// The height of the sync's words over the editor; zero when there are none.
private struct CoveredHeight: PreferenceKey {
    static let defaultValue: CGFloat = 0

    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) {
        value = max(value, nextValue())
    }
}
