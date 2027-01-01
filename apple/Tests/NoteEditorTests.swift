import MysyncCore
import SwiftUI
import UIKit

/// Shows the notes app's own editor, in the iPhone and iPad simulators, and
/// checks that the text stays where it is on the screen: while the sync
/// works, while a note is typed in, and when another device changed it.
/// scripts/test-note-editor.sh builds and runs it, against a test server.
@main
struct NoteEditorTests: App {
    @StateObject private var test = NoteEditorTest()

    var body: some Scene {
        WindowGroup {
            Group {
                if let notes = test.notes {
                    if UIDevice.current.userInterfaceIdiom == .pad {
                        NavigationSplitView { Text("Notes") } detail: { NavigationStack { NoteEditorView(notes: notes, id: test.id) } }
                    } else {
                        NavigationStack { NoteEditorView(notes: notes, id: test.id) }
                    }
                }
            }
            .task { await test.run() }
        }
    }
}

struct Failed: Error {
    let text: String
}

@MainActor
final class NoteEditorTest: ObservableObject {
    @Published private(set) var notes: NotesModel?
    private(set) var id = ""
    private var failures = 0
    /// Whether what `still` watches the text through is going on.
    private var acting = false

    private var window: UIWindow {
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.windows.first { $0.isKeyWindow } }.first!
    }

    func run() async {
        setvbuf(stdout, nil, _IONBF, 0)
        do {
            try await check()
            print(failures == 0 ? "PASSED" : "FAILED: \(failures) of what was to hold did not")
        } catch {
            print("FAILED: \((error as? Failed)?.text ?? "\(error)")")
        }
        exit(0)
    }

    private func check() async throws {
        let notes = try NotesModel(info: try await account())
        id = notes.create(title: "A long note") ?? ""
        notes.edit(id, text: Self.note)
        try await sync(notes)
        self.notes = notes
        await pause(2)
        guard let pane = find(window) else { throw Failed(text: "no editor") }
        let text = pane.text
        expect(text.contentOffset.y == 0, "a note opens at its start")
        await still(pane, "Part 1", "when another device wrote above the first line") { await self.writeElsewhere(notes) }
        // Done before the next: it would take along what is to wait there.
        try await sync(notes)

        // The sync at work, with the middle of the note on the screen and then its end.
        for place in ["Part 30", "Part 60"] {
            await scroll(text, to: place)
            await still(pane, place, "while a change waits") { await self.edit(notes, title: "Changed at \(place)") }
            expect(notes.status == "1 change to send", "the change waits, not: \(notes.status ?? "nothing")")
            await still(pane, place, "while it is sent") { try? await self.sync(notes) }
            await still(pane, place, "while something is said") {
                notes.say("Something that takes so many words to say that they do not fit on one line of any iPhone, and hardly on two.")
                await self.pause(3.5)
            }
        }
        await scrollToEnd(text)
        expectEnd(text, "scrolled to the end")
        await edit(notes, title: "Changed at the end")
        expectEnd(text, "while a change waits")
        try await sync(notes)

        // Another device's change, above what is read.
        await scroll(text, to: "Part 30")
        await still(pane, "Part 30", "when another device wrote above it") { await self.writeElsewhere(notes) }

        await still(pane, "Part 30", "when another device changed the note above and below it") {
            await self.changeElsewhere(notes, ["## Part 5\n": "## Pant 5\n", "## Part 55": "## Pant 55"])
        }
        // So too when the first line on the screen is one of those changed.
        if let place = text.position(from: text.beginningOfDocument, offset: range(of: "org/30)", in: text).location) {
            text.contentOffset.y = text.caretRect(for: place).minY - 4
        }
        await pause(0.3)
        await still(pane, "let part = 30", "when another device also changed the first line in sight") {
            await self.changeElsewhere(notes, ["## Part 6\n": "## Pant 6\n", "org/30)": "org/3O)", "## Part 56": "## Pant 56"])
        }

        // Typing in the middle, with the syncs that follow on it.
        text.selectedRange = NSRange(location: NSMaxRange(range(of: "Part 30", in: text)), length: 0)
        expect(text.becomeFirstResponder(), "the note can be typed in")
        await pause(2)
        await scroll(text, to: "Part 30")
        await still(pane, "Part 30", "while its line is typed on") {
            for letter in " typed **bold** and `code`" { await self.type(String(letter), in: text) }
        }
        await still(pane, "Part 30", "while lines are added under it") {
            for letter in "\n- one\n- two\nthree" { await self.type(String(letter), in: text) }
            for _ in 0..<8 {
                text.deleteBackward()
                await self.pause(0.05)
            }
        }
        await still(pane, "Part 30", "while what was typed is sent") { await self.pause(4) }
        expect(notes.unsent == 0, "what was typed is sent")
        await still(pane, "Part 30", "when another device wrote above the cursor") { await self.writeElsewhere(notes) }
        await scroll(text, to: "Part 30")
        await still(pane, "Part 30", "when another device changed the note above and below the cursor") {
            await self.changeElsewhere(notes, ["## Part 7\n": "## Pant 7\n", "## Part 57": "## Pant 57"])
        }
        expect(rest(text).hasPrefix("\nA line with"), "the cursor stays where it was between them, not before: \(rest(text))")
        // Some lines selected, and a change under what is on the screen.
        text.selectedRange = NSRange(location: range(of: "Part 30", in: text).location, length: 60)
        await scroll(text, to: "Part 30")
        await still(pane, "Part 30", "when another device wrote under what is selected") { await self.writeElsewhere(notes, after: true) }
        // A new line that begins as the one with the cursor does.
        text.selectedRange = NSRange(location: range(of: " 30 typed", in: text).location, length: 0)
        await scroll(text, to: "Part 30")
        await still(pane, "Part 30", "when another device wrote a line like its start over it") {
            await self.changeElsewhere(notes, ["## Part 30": "## Part\n## Part 30"])
        }
        expect(rest(text).hasPrefix(" 30 typed"), "the cursor stays in its line, not before: \(rest(text))")

        // Typing at the end.
        text.selectedRange = NSRange(location: text.textStorage.length, length: 0)
        await scrollToEnd(text)
        for letter in "\nThe last lines\nof the note" {
            await type(String(letter), in: text)
            // The system scrolls to a new line in its own time.
            for _ in 0..<10 where !inSight(text) { await pause(0.05) }
            if !inSight(text) { expectEnd(text, "typing \(letter.debugDescription) at the end") }
        }
        expectEnd(text, "typing at the end")
        await pause(4)
        expectEnd(text, "when that is sent")
        await still(pane, "of the note", "when another device wrote on after the cursor") {
            await self.writeElsewhere(notes, after: true)
        }
        expect(text.selectedRange.location == NSMaxRange(range(of: "of the note", in: text)), "the cursor stays on its line, not: \(text.selectedRange)")
        // At the start of a line, it goes with that line when one is added over it.
        text.selectedRange = NSRange(location: range(of: "of the note", in: text).location, length: 0)
        notes.edit(id, text: (notes.note(id)?.text ?? "").replacingOccurrences(of: "of the note", with: "and more\nof the note"))
        await pause(0.5)
        expect(text.selectedRange.location == range(of: "of the note", in: text).location, "the cursor goes with its line, not: \(text.selectedRange)")

        // What is typed after an emoji or another script looks like the rest.
        for end in ["🎉", "日本語"] {
            text.selectedRange = NSRange(location: NSMaxRange(range(of: end, in: text)), length: 0)
            await pause(0.2)
            await type("abc", in: text)
            let typed = text.textStorage.attribute(.font, at: range(of: end + "abc", in: text).location + (end as NSString).length, effectiveRange: nil) as? UIFont
            expect(typed == MarkdownStyle.body, "“abc” after \(end) is in the editor's font, not: \(typed?.fontName ?? "none")")
        }
        await checkCursor(text, notes)
        text.resignFirstResponder()
        await pause(1)
        expect(notes.note(id)?.text == text.textStorage.string, "what is shown is what is kept")
    }

    /// Where the cursor, the bar, is to be when another device has changed
    /// a note from the first to the second.
    private func checkCursor(_ text: UITextView, _ notes: NotesModel) async {
        for (was, now) in [
            // Its line is changed, and another reads as it did.
            ("Ta|sk\none\nTask\ntwo", "Ta|sk!\none\nTask\ntwo"),
            ("two\nmi|lk\none\nend", "two\nmi|lk?\none\nmilk\nend"),
            // Its line is the same, between two that are changed.
            ("one\ntwo\nth|ree\nfour\nfive", "one\ntwo!\nth|ree\nfour!\nfive"),
            ("one\ntwo\nth|ree\nfour\nfive", "one!\ntwo\nth|ree\nfour\nfive!"),
            // Lines put in over it, and under it.
            ("one\nTitle| details", "one\nTitle\nTitle| details"),
            ("foo\nb|ar", "foo\nbaz\nb|ar"),
            ("one\n|two", "one\n\n|two"),
            ("one|\ntwo", "one|!\nnew\ntwo"),
            ("one|", "one|\ntwo"),
        ] {
            let place = { (marked: String) in (marked as NSString).range(of: "|").location }
            let plain = { (marked: String) in marked.replacingOccurrences(of: "|", with: "") }
            notes.edit(id, text: plain(was))
            await pause(0.3)
            text.selectedRange = NSRange(location: place(was), length: 0)
            notes.edit(id, text: plain(now))
            await pause(0.3)
            expect(text.text == plain(now) && text.selectedRange.location == place(now),
                   "\(was.debugDescription) becomes \(now.debugDescription), not with the cursor at \(text.selectedRange.location)")
        }
    }

    /// Something of everything the editor styles, long enough to scroll.
    private static let note = (1...60).map { part in
        """
        ## Part \(part)
        A line with **bold**, *italic*, `code` and a [link](https://example.org/\(part)) that is long enough to take more than one line on the screen of any iPhone.
        - [ ] one thing 🎉
        - another, in another script: 日本語
        > said by somebody
        | name | number |
        | --- | --- |
        | part | \(part) |
        ```
        let part = \(part)
        ```
        """
    }.joined(separator: "\n\n")

    // ---------------------------------------------------------- what is where

    private func range(of words: String, in text: UITextView) -> NSRange {
        (text.text as NSString).range(of: words)
    }

    /// How far down the window these words are.
    private func down(_ words: String, in text: UITextView) -> CGFloat {
        guard let place = text.position(from: text.beginningOfDocument, offset: range(of: words, in: text).location) else { return .nan }
        return text.convert(text.caretRect(for: place), to: window).minY
    }

    /// Looks at where the words are many times a second for as long as
    /// `action` takes: they are not to move, not even for a moment.
    private func still(_ pane: EditorPane, _ words: String, _ when: String, _ action: @escaping () async -> Void) async {
        let text = pane.text
        let (was, height) = (down(words, in: text), text.contentSize.height)
        let frame = pane.convert(pane.bounds, to: window)
        var (moved, resized, grown) = (CGFloat.zero, false, CGFloat.zero)
        acting = true
        let work = Task {
            await action()
            acting = false
        }
        while acting {
            await pause(0.016)
            let off = down(words, in: text) - was
            if abs(off) > abs(moved) { moved = off }
            if pane.convert(pane.bounds, to: window) != frame { resized = true }
            if abs(text.contentSize.height - height) > abs(grown) { grown = text.contentSize.height - height }
        }
        await work.value
        expect(abs(moved) <= 1, "“\(words)” does not move \(when) (moved \(moved), text grew \(grown))")
        expect(!resized, "the editor keeps its size \(when)")
    }

    private func inSight(_ text: UITextView) -> Bool {
        text.layoutIfNeeded()
        let line = text.caretRect(for: text.endOfDocument)
        return line.minY >= text.bounds.minY && line.maxY <= text.bounds.maxY + 1
    }

    private func expectEnd(_ text: UITextView, _ when: String) {
        expect(inSight(text), "the last line is in sight \(when): \(text.caretRect(for: text.endOfDocument)) in \(text.bounds)")
    }

    /// What comes after the cursor, for a few letters.
    private func rest(_ text: UITextView) -> String {
        String((text.text as NSString).substring(from: text.selectedRange.location).prefix(20))
    }

    private func end(of text: UITextView) -> CGFloat {
        max(0, text.contentSize.height + text.adjustedContentInset.bottom - text.bounds.height)
    }

    // --------------------------------------------------------------- doing it

    private func expect(_ holds: Bool, _ what: String) {
        print(holds ? "ok: \(what)" : "not so: \(what)")
        if !holds { failures += 1 }
    }

    private func pause(_ seconds: Double) async {
        try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9))
    }

    private func find(_ view: UIView) -> EditorPane? {
        if let pane = view as? EditorPane { return pane }
        return view.subviews.lazy.compactMap { self.find($0) }.first
    }

    /// More than once: the text's height is an estimate until its end is laid out.
    private func scrollToEnd(_ text: UITextView) async {
        for _ in 0..<3 {
            text.setContentOffset(CGPoint(x: 0, y: end(of: text)), animated: false)
            await pause(0.3)
        }
    }

    /// Brings these words near the top of the editor.
    private func scroll(_ text: UITextView, to words: String) async {
        for _ in 0..<3 {
            guard let place = text.position(from: text.beginningOfDocument, offset: range(of: words, in: text).location) else { return }
            text.setContentOffset(CGPoint(x: 0, y: min(end(of: text), text.caretRect(for: place).minY - 40)), animated: false)
            await pause(0.3)
        }
    }

    private func type(_ letter: String, in text: UITextView) async {
        text.insertText(letter)
        await pause(0.05)
    }

    /// What a sync brings that another device wrote at the start of the
    /// note, or at its end.
    private func writeElsewhere(_ notes: NotesModel, after: Bool = false) async {
        let text = notes.note(id)?.text ?? ""
        let more = "Written elsewhere\n\nin several lines"
        notes.edit(id, text: after ? "\(text)\n\(more)" : "\(more)\n\(text)")
        await pause(1)
    }

    /// What a sync brings when another device put other words for these.
    private func changeElsewhere(_ notes: NotesModel, _ words: [String: String]) async {
        var text = notes.note(id)?.text ?? ""
        for (old, new) in words {
            expect(text.contains(old), "the note has “\(old)” to change")
            text = text.replacingOccurrences(of: old, with: new)
        }
        notes.edit(id, text: text)
        await pause(1)
    }

    /// A change that waits to be sent until the test says so.
    private func edit(_ notes: NotesModel, title: String) async {
        notes.edit(id, title: title)
        notes.stop()
        await pause(0.7)
    }

    private func sync(_ notes: NotesModel) async throws {
        notes.syncSoon(after: 0)
        for _ in 0..<100 where notes.unsent > 0 || notes.syncing { await pause(0.1) }
        if notes.unsent > 0 { throw Failed(text: "the server does not take the note: \(notes.connection)") }
    }

    private func account() async throws -> SessionInfo {
        guard let server = ProcessInfo.processInfo.environment["MYSYNC_TEST_SERVER"] else { throw Failed(text: "MYSYNC_TEST_SERVER is not set") }
        let (username, password) = ("editor\(UInt32.random(in: 0 ... .max))", UUID().uuidString)
        return try await Task.detached {
            try MysyncCore.check(response: await send(try registerRequest(server: server, username: username, password: password)))
            let steps = SignIn(server: server, username: username, device: "Editor test")
            let params = await send(steps.paramsRequest())
            return try steps.session(login: await send(try steps.loginRequest(password: password, code: "", params: params)))
        }.value
    }
}
