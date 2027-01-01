import MysyncCore
import SwiftUI
import UIKit

/// Shows the notes app's own editor, in the iPhone and iPad simulators, and
/// checks that the end of a note stays clear of the sync's words under it.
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
    /// Where the keyboard on the screen begins, if it is up.
    private var keyboard = CGFloat.infinity

    private var window: UIWindow {
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.windows.first { $0.isKeyWindow } }.first!
    }

    func run() async {
        setvbuf(stdout, nil, _IONBF, 0)
        do {
            try await check()
            print("PASSED")
        } catch {
            print("FAILED: \((error as? Failed)?.text ?? "\(error)")")
        }
        exit(0)
    }

    private func check() async throws {
        NotificationCenter.default.addObserver(forName: UIResponder.keyboardWillChangeFrameNotification, object: nil, queue: .main) { [weak self] note in
            let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
            MainActor.assumeIsolated { self?.keyboard = frame.map { $0.height > 0 ? $0.minY : .infinity } ?? .infinity }
        }
        let notes = try NotesModel(info: try await account())
        id = notes.create(title: "A long note") ?? ""
        notes.edit(id, text: (1...80).map { "Line \($0) of a note that is long enough to scroll" }.joined(separator: "\n"))
        try await sync(notes)
        self.notes = notes
        await pause(2)
        guard let pane = find(window) else { throw Failed(text: "no editor") }
        let text = pane.text

        try expect(text.contentOffset.y == 0, "a note opens at its start")
        try expect(gap(pane) == 0, "all of the editor is the note's when nothing is to be sent, less \(gap(pane))")

        // The words come up while the end is on the screen, and go again.
        await scrollToEnd(text)
        try expectEnd(pane, "scrolled to the end")
        await edit(notes, title: "Changed once")
        try expect(notes.status == "1 change to send", "the change waits, not: \(notes.status ?? "nothing")")
        try expectEnd(pane, "when the words come up")
        await scrollToEnd(text)
        try expectEnd(pane, "scrolled to the end under the words")
        // More of them: they take several lines on an iPhone.
        notes.say("Something that takes so many words to say that they do not fit on one line of any iPhone, and hardly on two.")
        await pause(0.7)
        try expectEnd(pane, "when the words grow")
        try await sync(notes)
        await pause(4)
        try expect(notes.said == nil && notes.status == nil, "all is saved")
        try expect(gap(pane) == 0, "the room the words took is given back, but for \(gap(pane))")
        try expect(text.contentOffset.y <= end(of: text) + 1, "nothing is left under the note's end")
        try expectEnd(pane, "when the words are gone")

        // Someone reading further up is left where they are.
        text.setContentOffset(CGPoint(x: 0, y: 300), animated: false)
        await pause(0.3)
        await edit(notes, title: "Changed twice")
        try expect(text.contentOffset.y == 300, "the text stays where it is read, not: \(text.contentOffset.y)")
        try await sync(notes)
        await pause(0.7)

        // Typing at the end, with the keyboard up.
        await scrollToEnd(text)
        text.selectedTextRange = text.textRange(from: text.endOfDocument, to: text.endOfDocument)
        try expect(text.becomeFirstResponder(), "the note can be typed in")
        await pause(2)
        text.insertText("\nThe last line")
        notes.stop()
        await pause(0.7)
        try expect(notes.status != nil, "what was typed waits")
        try expectEnd(pane, "typing at the end")
        if pane.showsBar {
            let helpers = pane.bar.convert(pane.bar.bounds, to: window)
            try expect(helpers.maxY <= wordsTop(pane) + 1, "the helpers are over the words: \(helpers), \(wordsTop(pane))")
        }
        text.resignFirstResponder()
        await pause(1.5)
        try checkCursor()
    }

    /// A note that just fits: the end makes way for the words unless that
    /// would push out the line being typed on.
    private func checkCursor() throws {
        let pane = EditorPane(barBelow: false)
        pane.text.text = "one\ntwo\nthree\nfour\nfive"
        pane.frame = CGRect(x: 0, y: 0, width: 300, height: 400)
        window.addSubview(pane)
        defer { pane.removeFromSuperview() }
        pane.layoutIfNeeded()
        pane.frame.size.height = pane.text.contentSize.height
        pane.layoutIfNeeded()
        try expect(pane.text.becomeFirstResponder(), "the short note can be typed in")
        pane.text.selectedRange = NSRange(location: 0, length: 0)
        pane.text.contentOffset = .zero
        pane.cover(60)
        let first = pane.text.caretRect(for: pane.text.beginningOfDocument)
        try expect(first.minY >= pane.text.contentOffset.y, "the first line stays while it is typed on: \(first), \(pane.text.contentOffset)")
        pane.cover(0)
        pane.text.contentOffset = .zero
        pane.text.selectedRange = NSRange(location: pane.text.textStorage.length, length: 0)
        pane.text.contentOffset = .zero
        pane.cover(60)
        try expect(abs(pane.text.contentOffset.y - 60) <= 1, "the end makes way: \(pane.text.contentOffset)")

        // A newline has moved the caret just past the old bottom, before
        // UIKit has finished scrolling it into view.
        pane.cover(0)
        let last = pane.text.caretRect(for: pane.text.endOfDocument)
        pane.frame.size.height = last.minY
        pane.layoutIfNeeded()
        pane.text.contentOffset = .zero
        pane.cover(20)
        try expect(pane.text.bounds.maxY + 1 >= last.maxY, "the new line clears the bar: \(last) in \(pane.text.bounds)")
        pane.text.resignFirstResponder()
    }

    // ---------------------------------------------------------- what is where

    /// Where the sync's words begin, on the window. They are at the foot of
    /// the screen, over the keyboard if it is up.
    private func wordsTop(_ pane: EditorPane) -> CGFloat {
        guard let notes, notes.said != nil || notes.status != nil else { return .infinity }
        let size = UIHostingController(rootView: SyncStatus(notes: notes)).sizeThatFits(in: CGSize(width: pane.bounds.width, height: 1000))
        return min(window.bounds.maxY - window.safeAreaInsets.bottom, keyboard) - size.height
    }

    /// The last line is on the screen in full: not cut off, not under the words.
    private func expectEnd(_ pane: EditorPane, _ when: String) throws {
        let text = pane.text
        let line = text.convert(text.caretRect(for: text.endOfDocument), to: window)
        let shown = text.convert(text.bounds, to: window)
        try expect(line.minY >= shown.minY && line.maxY <= shown.maxY + 1 && line.maxY <= wordsTop(pane) + 1,
                   "the last line is in sight \(when): \(line) in \(shown), words from \(wordsTop(pane))")
    }

    /// The room between the text and the foot of the editor.
    private func gap(_ pane: EditorPane) -> CGFloat {
        pane.bounds.maxY - pane.text.frame.maxY
    }

    private func end(of text: UITextView) -> CGFloat {
        max(0, text.contentSize.height + text.adjustedContentInset.bottom - text.bounds.height)
    }

    // --------------------------------------------------------------- doing it

    private func expect(_ holds: Bool, _ what: String) throws {
        print(holds ? "ok: \(what)" : "not so: \(what)")
        if !holds { throw Failed(text: what) }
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

    /// A change that waits to be sent until the test says so.
    private func edit(_ notes: NotesModel, title: String) async {
        notes.edit(id, title: title)
        notes.stop()
        await pause(0.7)
    }

    private func sync(_ notes: NotesModel) async throws {
        notes.syncSoon(after: 0)
        for _ in 0..<100 where notes.unsent > 0 || notes.syncing { await pause(0.1) }
        try expect(notes.unsent == 0, "the server has the note: \(notes.connection)")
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
