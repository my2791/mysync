import Combine
import GameController
import MysyncCore
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// The editor for a note's text. The text stays plain Markdown; the view
/// shows it styled, lines up its tables, shows links to other notes by
/// their titles and pictures as pictures, as the web app's editor does.
/// SwiftUI's own TextEditor cannot do that, nor switch off smart dashes and
/// quotes, which turn `---` into `—-` and so break tables and code.
struct MarkdownTextView: UIViewRepresentable {
    /// What to show. It only replaces what is in the view where it differs.
    let text: () -> String?
    var links = NoteLinks()
    /// The pictures in the text, and how the screen around the editor adds one.
    var pictures: NotePictureStore?
    var adding: NotePictureRequests?
    /// Whether the keyboard may check spelling, correct and capitalise.
    var assistance = true
    /// Lets the screen around the editor open the search within the note.
    var find: NoteFind?
    /// Called at once for every change the user makes.
    let changed: (String, String) -> String

    func makeCoordinator() -> Coordinator {
        Coordinator(links: links, changed: changed)
    }

    func makeUIView(context: Context) -> EditorPane {
        // On an iPhone the helpers sit on the keyboard. On an iPad they are
        // a row under the text, no wider than the note: the keyboard's own
        // row would span the whole screen, the list of notes included, and
        // with a hardware keyboard would never go away.
        let pane = EditorPane(barBelow: UIDevice.current.userInterfaceIdiom == .pad)
        let view = pane.text
        view.delegate = context.coordinator
        view.typingAttributes = MarkdownStyle.typing
        view.smartDashesType = .no
        view.smartQuotesType = .no
        view.smartInsertDeleteType = .no
        view.alwaysBounceVertical = true
        view.keyboardDismissMode = .interactive
        view.textContainerInset = UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
        view.backgroundColor = .clear
        // The system's own find and replace: its bar sits above the keyboard,
        // and Cmd+F opens it from a hardware keyboard.
        view.isFindInteractionEnabled = true
        find?.view = view
        context.coordinator.pictures = pictures
        context.coordinator.adding = adding
        context.coordinator.attach(to: pane)
        return pane
    }

    static func dismantleUIView(_ pane: EditorPane, coordinator: Coordinator) {
        coordinator.leave()
    }

    func updateUIView(_ pane: EditorPane, context: Context) {
        let view = pane.text
        context.coordinator.changed = changed
        context.coordinator.links = links
        find?.view = view
        if (view.autocorrectionType != .no) != assistance {
            view.autocorrectionType = assistance ? .default : .no
            view.spellCheckingType = assistance ? .default : .no
            view.autocapitalizationType = assistance ? .sentences : .none
            // The keyboard only takes these up when it is shown anew.
            view.reloadInputViews()
        }
        // Read at render time. A queued update may predate the last key.
        if let latest = text() { context.coordinator.show(latest) }
        // The other notes' titles may have changed, and so may the pictures.
        context.coordinator.drawLinks()
    }

    final class Coordinator: NSObject, UITextViewDelegate, UIGestureRecognizerDelegate, NSTextStorageDelegate {
        var changed: (String, String) -> String
        var links: NoteLinks
        var pictures: NotePictureStore?
        var adding: NotePictureRequests?
        private var watching: AnyCancellable?
        /// Where the pictures that are on their way go: places in the view
        /// by ticket, moved with the text around them. A few numbers, kept
        /// as long as the editor.
        private var places: [Int: Int] = [:]
        private var tickets = 0
        /// The ticket whose picture is going in now.
        private var landing: Int?
        /// The pictures that arrived while a character was being composed,
        /// in the order they came: they go in when that is done (`landArrived`).
        private var arrived: [(picture: NotePicture, ticket: Int?)] = []
        /// Whether `landArrived` is on its way.
        private var landingSoon = false
        /// Whether `linkify` is at work, which moves the places itself.
        private var linking = false
        private weak var view: EditorTextView?
        private weak var pane: EditorPane?
        private let placeholder = UILabel()
        private var bar: EditorBar { pane?.bar ?? spare }
        private let spare = EditorBar()
        /// Whether the keyboard on the screen is showing.
        private var onScreenKeyboard = false
        /// What Return would choose from: the notes or commands offered for
        /// what is being typed, when it is typed on a hardware keyboard.
        private var offered: [EditorBar.Item] = []
        private var chosen = 0
        /// Where the "/" or "[[" is whose offers Escape sent away.
        private var dismissed: Int?
        /// The tables in the text, as the core laid them out at the last change.
        private var tables: [TextTable] = []
        private var buffer = NoteEditorBuffer()
        /// Whether a look at what the find bar may have replaced is on its way.
        private var checking = false

        init(links: NoteLinks, changed: @escaping (String, String) -> String) {
            self.links = links
            self.changed = changed
        }

        func attach(to pane: EditorPane) {
            let view = pane.text
            self.pane = pane
            self.view = view
            placeholder.text = "Write something, or type / for formatting…"
            placeholder.font = MarkdownStyle.body
            placeholder.textColor = .placeholderText
            placeholder.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(placeholder)
            NSLayoutConstraint.activate([
                placeholder.topAnchor.constraint(equalTo: view.topAnchor, constant: 12),
                placeholder.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 17),
            ])
            bar.hide = { [weak view] in view?.resignFirstResponder() }
            if !pane.barBelow { view.inputAccessoryView = bar }
            // Whether a table fits depends on how wide the view is.
            view.resized = { [weak self] in self?.restyle() }
            view.plain = { [weak self] in self?.plain($0) ?? "" }
            view.format = { [weak self] label in
                if let command = SlashCommand.all.first(where: { $0.label == label }) { self?.run(command) }
            }
            view.choosing = { [weak self] in self?.offered.isEmpty == false }
            view.inTable = { [weak self] in self?.place() != nil }
            view.back = { [weak self] in
                guard let self else { return }
                if !self.step(-1) { self.moveCell(-1) }
            }
            view.escape = { [weak self] in
                self?.dismissed = self?.offer()?.at
                self?.updateBar()
            }
            view.pictureStep = { [weak self] step in self?.pictureStep(step) }
            if let adding {
                view.pastePicture = { [weak adding] picture in adding?.add(picture) }
                adding.place = { [weak self] in self?.remember() }
                adding.insert = { [weak self] text, ticket in self?.insert(text, at: ticket) ?? false }
            }
            // A picture is drawn when it has been fetched, and again when a sync brought news of it.
            watching = pictures?.changed.sink { [weak self] _ in self?.drawLinks() }
            // Which helpers show depends on what is typed on.
            let centre = NotificationCenter.default
            centre.addObserver(self, selector: #selector(keyboardMoved), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
            centre.addObserver(self, selector: #selector(keyboardMoved), name: UIResponder.keyboardWillHideNotification, object: nil)
            centre.addObserver(self, selector: #selector(keyboardsChanged), name: .GCKeyboardDidConnect, object: nil)
            centre.addObserver(self, selector: #selector(keyboardsChanged), name: .GCKeyboardDidDisconnect, object: nil)
            let tap = UITapGestureRecognizer(target: self, action: #selector(tapped))
            tap.delegate = self
            view.addGestureRecognizer(tap)
            view.textStorage.delegate = self
            restyle()
        }

        /// Whether typing is on a hardware keyboard: one is there, and the
        /// one on the screen is not up.
        private var hardwareKeys: Bool {
            GCKeyboard.coalesced != nil && !onScreenKeyboard
        }

        @objc private func keyboardMoved(_ note: Notification) {
            var height: CGFloat = 0
            if note.name != UIResponder.keyboardWillHideNotification, let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect {
                height = frame.intersection(view?.window?.screen.bounds ?? UIScreen.main.bounds).height
            }
            // With a hardware keyboard there is at most a thin strip.
            onScreenKeyboard = height > 120
            updateBar()
        }

        @objc private func keyboardsChanged() {
            updateBar()
        }

        func textViewDidBeginEditing(_ view: UITextView) {
            updateBar()
        }

        func textViewDidEndEditing(_ view: UITextView) {
            updateBar()
            arrivedSoon()
        }

        func textStorage(_ storage: NSTextStorage, willProcessEditing edited: NSTextStorage.EditActions, range: NSRange, changeInLength: Int) {
            if edited.contains(.editedCharacters) { MarkdownStyle.forget(storage, range) }
        }

        /// A replace from the find bar changes the text without the view
        /// saying so the way it does for typing. Whatever changed the
        /// characters, the note is saved if it now reads differently.
        func textStorage(_ storage: NSTextStorage, didProcessEditing edited: NSTextStorage.EditActions, range: NSRange, changeInLength: Int) {
            guard edited.contains(.editedCharacters) else { return }
            if !linking { movePlaces(from: range.location, was: range.length - changeInLength, by: changeInLength) }
            guard !checking else { return }
            checking = true
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.checking = false
                guard let view = self.view, view.markedTextRange == nil, self.plain() != self.buffer.shown else { return }
                self.textViewDidChange(view)
            }
        }

        /// Keeps the places of the pictures that are on their way where they
        /// were asked for, through a change that put other text for `was`
        /// characters at `from` and made the text `by` longer. What is typed
        /// at a place comes after it, so that the picture lands before it;
        /// the picture going in, and those asked for later at its place, go
        /// after it.
        private func movePlaces(from: Int, was: Int, by: Int) {
            for (ticket, place) in places {
                let behind = was > 0 || place > from || (landing.map { ticket >= $0 } ?? false)
                if place >= from + was, behind {
                    places[ticket] = place + by
                } else if place > from {
                    places[ticket] = from
                }
            }
        }

        /// Brings in a text from outside: the note being opened, or a sync.
        /// Only the part that differs is replaced, so the cursor stays put,
        /// and what is being read or written stays where it is on the screen.
        func show(_ text: String) {
            guard let view else { return }
            let current = plain()
            guard view.markedTextRange == nil, buffer.display(text, over: current) else { return }
            if let part = halfway(from: current, to: text) { change(to: part) }
            change(to: text)
        }

        private func change(to text: String) {
            guard let view else { return }
            let current = plain()
            let (old, new) = (current as NSString, text as NSString)
            if old.isEqual(to: text) { return }
            var start = 0
            let limit = min(old.length, new.length)
            while start < limit, old.character(at: start) == new.character(at: start) { start += 1 }
            var (oldEnd, newEnd) = (old.length, new.length)
            while oldEnd > start, newEnd > start, old.character(at: oldEnd - 1) == new.character(at: newEnd - 1) {
                oldEnd -= 1
                newEnd -= 1
            }
            // Lines put in over one that begins as they do read as put in
            // from its middle: they are taken to be over it. So for lines
            // taken out.
            if (start == oldEnd) != (start == newEnd) {
                let (longer, end) = start == oldEnd ? (new, newEnd) : (old, oldEnd)
                let feed = ("\n" as NSString).character(at: 0)
                var back = 0
                while back < start, longer.character(at: start - back - 1) != feed,
                      longer.character(at: start - back - 1) == longer.character(at: end - back - 1) { back += 1 }
                if longer.character(at: end - back - 1) == feed,
                   back == start || longer.character(at: start - back - 1) == feed {
                    start -= back
                    oldEnd -= back
                    newEnd -= back
                }
            }
            // The view holds each link and each picture as one character: never cut one in two.
            let shown = Self.marks(in: current).map { $0.range }
            for link in shown {
                if start > link.location, start < NSMaxRange(link) { start = link.location }
                if oldEnd > link.location, oldEnd < NSMaxRange(link) {
                    newEnd += NSMaxRange(link) - oldEnd
                    oldEnd = NSMaxRange(link)
                }
            }
            // From places in the text to places in the view.
            let place = { (at: Int) in at - shown.filter { NSMaxRange($0) <= at }.reduce(0) { $0 + $1.length - 1 } }
            let (from, to) = (place(start), place(oldEnd))
            let insert = new.substring(with: NSRange(location: start, length: newEnd - start))
            var cursor = view.selectedRange.location
            if old.length == 0 {
                cursor = 0
            } else if cursor == from, from == view.textStorage.length, insert.hasPrefix("\n") {
                // Lines added under the last one, which the cursor ends: it stays on its own.
            } else if cursor >= to {
                cursor += (insert as NSString).length - (to - from)
            } else if cursor > from {
                cursor = from + (insert as NSString).length
            }
            steadily(from, to) {
                view.textStorage.replaceCharacters(in: NSRange(location: from, length: to - from), with: NSAttributedString(string: insert, attributes: MarkdownStyle.typing))
                view.selectedRange = NSRange(location: cursor, length: 0)
                // What could be undone no longer fits the text.
                view.undoManager?.removeAllActions()
                linkify()
                restyle()
            }
        }

        /// What is to stay where it is on the screen: the start of what is
        /// selected, if it is being written and in sight, or else of the
        /// first line that is in sight.
        private func anchor() -> (place: UITextPosition, written: Bool)? {
            guard let view, view.textStorage.length > 0 else { return nil }
            if view.isFirstResponder, let cursor = view.selectedTextRange?.start, view.bounds.contains(view.caretRect(for: cursor)) {
                return (cursor, true)
            }
            return view.closestPosition(to: CGPoint(x: view.textContainerInset.left, y: view.contentOffset.y)).map { ($0, false) }
        }

        /// A sync can change a note in several places. Seen as one change,
        /// they take what is between them along, though it is the same as
        /// before. So where a line in sight is still there, this is the text
        /// with only what comes after it and its like changed: what is left
        /// to change then comes before it.
        private func halfway(from old: String, to new: String) -> String? {
            guard let view, let place = anchor()?.place,
                  let foot = view.closestPosition(to: CGPoint(x: view.bounds.maxX, y: view.bounds.maxY)) else { return nil }
            let inText = { (position: UITextPosition) in
                self.plain(NSRange(location: 0, length: view.offset(from: view.beginningOfDocument, to: position))).utf16.count
            }
            let (first, last) = (inText(place), inText(foot))
            let (was, now) = (old.components(separatedBy: "\n"), new.components(separatedBy: "\n"))
            var end = -1
            for (index, line) in was.enumerated() {
                let start = end + 1
                end = start + line.utf16.count
                if end < first || line.isEmpty { continue }
                if start > last { break }
                // Of the places it may be at now, the one with the most around it the same.
                var best = (lines: 0, was: 0, now: 0)
                for other in now.indices where now[other] == line {
                    var (up, down) = (0, 1)
                    while up < min(index, other), was[index - up - 1] == now[other - up - 1] { up += 1 }
                    while index + down < was.count, other + down < now.count, was[index + down] == now[other + down] { down += 1 }
                    if up + down > best.lines { best = (up + down, index + down, other + down) }
                }
                if best.lines > 0 { return (was[..<best.was] + now[best.now...]).joined(separator: "\n") }
            }
            return nil
        }

        /// Makes a change to the text from `from` to `to`, and leaves the
        /// `anchor` where it is on the screen.
        private func steadily(_ from: Int, _ to: Int, _ change: () -> Void) {
            guard let view, var (place, written) = anchor() else { return change() }
            let (top, start) = (view.contentOffset.y, view.beginningOfDocument)
            var at = view.offset(from: start, to: place)
            if from < at, at < to {
                // It is changed itself: what comes after it stays, if that is in sight.
                guard let next = view.position(from: start, offset: to), view.bounds.contains(view.caretRect(for: next)) else { return change() }
                (place, written, at) = (next, false, to)
            }
            let after = view.textStorage.length - at
            let was = view.caretRect(for: place).minY
            change()
            view.layoutIfNeeded()
            // The cursor knows where it went, also when the change is right at it.
            guard let now = written ? view.selectedTextRange?.start
                : view.position(from: view.beginningOfDocument, offset: at >= to ? view.textStorage.length - after : at) else { return }
            let end = max(0, view.contentSize.height + view.adjustedContentInset.bottom - view.bounds.height)
            let y = min(max(min(0, top), top + view.caretRect(for: now).minY - was), end)
            // Setting it, even to what it is, would stop a scroll under way.
            if abs(y - view.contentOffset.y) > 0.5 { view.contentOffset.y = y }
        }

        /// The links to notes and the pictures in a text, in the order they
        /// come: where each is, and what the view shows in its place.
        private static func marks(in text: String) -> [(range: NSRange, mark: NSTextAttachment)] {
            let string = text as NSString
            let whole = NSRange(location: 0, length: string.length)
            var found: [(range: NSRange, mark: NSTextAttachment)] = []
            for match in NoteLink.pattern.matches(in: text, range: whole) {
                found.append((match.range, NoteLink(id: string.substring(with: match.range(at: 1)))))
            }
            for match in NotePicture.pattern.matches(in: text, range: whole) {
                let picture = NotePicture(text: string.substring(with: match.range), name: string.substring(with: match.range(at: 1)), id: string.substring(with: match.range(at: 2)))
                found.append((match.range, picture))
            }
            return found.sorted { $0.range.location < $1.range.location }
        }

        /// The note's text: what the view holds, each link as its id again
        /// and each picture as its Markdown.
        private func plain(_ range: NSRange? = nil) -> String {
            guard let storage = view?.textStorage else { return "" }
            var text = ""
            storage.enumerateAttribute(.attachment, in: range ?? NSRange(location: 0, length: storage.length)) { value, part, _ in
                if let link = value as? NoteLink {
                    text += String(repeating: link.text, count: part.length)
                } else if let picture = value as? NotePicture {
                    text += String(repeating: picture.text, count: part.length)
                } else {
                    text += (storage.string as NSString).substring(with: part)
                }
            }
            return text
        }

        /// Turns every link that is there as text into one shown by title,
        /// and every picture into one shown as a picture.
        private func linkify() {
            guard let view else { return }
            let storage = view.textStorage
            let found = Self.marks(in: storage.string)
            if found.isEmpty { return }
            var cursor = view.selectedRange.location
            // A place after a mark moves up with it; one inside it goes after it.
            let moved = { (at: Int, range: NSRange) -> Int in
                at >= NSMaxRange(range) ? at - (range.length - 1) : (at > range.location ? range.location + 1 : at)
            }
            // Several marks are one change to the text: the places are moved here, mark by mark.
            linking = true
            storage.beginEditing()
            for (range, mark) in found.reversed() {
                storage.replaceCharacters(in: range, with: NSAttributedString(attachment: mark))
                cursor = moved(cursor, range)
                for (ticket, place) in places { places[ticket] = moved(place, range) }
            }
            storage.endEditing()
            linking = false
            view.selectedRange = NSRange(location: cursor, length: 0)
            view.undoManager?.removeAllActions()
        }

        /// Shows each link with the current title of its note, and each
        /// picture as it stands now: fetched, on its way, or gone.
        func drawLinks() {
            guard let view else { return }
            let storage = view.textStorage
            let room = view.room
            var stale: [(NSTextAttachment, NSRange)] = []
            storage.enumerateAttribute(.attachment, in: NSRange(location: 0, length: storage.length)) { value, part, _ in
                if let link = value as? NoteLink, link.draw(title: links.title(link.id), traits: view.traitCollection) { stale.append((link, part)) }
                if let picture = value as? NotePicture, let pictures,
                   picture.draw(pictures.shown(picture.id), width: room > 0 ? room : 320, traits: view.traitCollection) { stale.append((picture, part)) }
            }
            if stale.isEmpty { return }
            // Set again, so that the text is laid out around the new size.
            storage.beginEditing()
            for (link, part) in stale { storage.addAttribute(.attachment, value: link, range: part) }
            storage.endEditing()
        }

        @objc private func tapped(_ tap: UITapGestureRecognizer) {
            guard let view, let position = view.closestPosition(to: tap.location(in: view)) else { return }
            let at = view.offset(from: view.beginningOfDocument, to: position)
            for index in [at - 1, at] where index >= 0 && index < view.textStorage.length {
                guard let link = view.textStorage.attribute(.attachment, at: index, effectiveRange: nil) as? NoteLink,
                      let from = view.position(from: view.beginningOfDocument, offset: index),
                      let to = view.position(from: from, offset: 1),
                      let span = view.textRange(from: from, to: to),
                      view.firstRect(for: span).insetBy(dx: -3, dy: -3).contains(tap.location(in: view)) else { continue }
                view.resignFirstResponder()
                links.open(link.id)
                return
            }
        }

        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            true
        }

        private func restyle() {
            guard let view else { return }
            placeholder.isHidden = !view.text.isEmpty
            // Not in the middle of composing a character: that would end it.
            if view.markedTextRange != nil { return }
            tables = tableLayout(text: view.text)
            MarkdownStyle.apply(to: view.textStorage, tables: tables, width: view.room > 0 ? view.room : .greatestFiniteMagnitude)
            drawLinks()
            view.typingAttributes = MarkdownStyle.typing
            updateBar()
        }

        func textViewDidChange(_ view: UITextView) {
            // A link typed or pasted in full becomes one shown by title.
            if view.markedTextRange == nil { linkify() }
            let text = plain()
            if let shown = buffer.edited(to: text) {
                let saved = changed(shown, text)
                // Include any lines merged by the core before the next key.
                if saved != text { show(saved) }
            }
            restyle()
            arrivedSoon()
        }

        func textViewDidChangeSelection(_ view: UITextView) {
            updateBar()
            arrivedSoon()
        }

        func textView(_ view: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String) -> Bool {
            // From a hardware keyboard, Return takes the offer that is
            // marked and Tab marks the next one.
            if text == "\n" { return !(choose() || newTableRow()) }
            if text == "\t" { return !(step(1) || moveCell(1)) }
            return true
        }

        private func choose() -> Bool {
            guard offered.indices.contains(chosen) else { return false }
            offered[chosen].action()
            return true
        }

        private func step(_ by: Int) -> Bool {
            if offered.isEmpty { return false }
            chosen = (chosen + by + offered.count) % offered.count
            updateBar()
            return true
        }

        // ---------------------------------------------------------- tables
        // What Tab and Enter do in a table is the same as in the web app.

        private struct Place {
            let table: TextTable
            let row: Int
            let line: NSRange
            var cells: [TableCell] { table.rows[row] }
        }

        /// The table row the cursor is in, if it is in one.
        private func place() -> Place? {
            guard let view, view.selectedRange.length == 0 else { return nil }
            let lines = MarkdownStyle.lines(of: view.text as NSString)
            let cursor = view.selectedRange.location
            guard let index = lines.firstIndex(where: { cursor >= $0.location && cursor <= NSMaxRange($0) }) else { return nil }
            for table in tables {
                let row = index - Int(table.line)
                if row >= 0, row < table.rows.count { return Place(table: table, row: row, line: lines[index]) }
            }
            return nil
        }

        private func line(_ index: Int) -> NSRange? {
            guard let view else { return nil }
            let lines = MarkdownStyle.lines(of: view.text as NSString)
            return index >= 0 && index < lines.count ? lines[index] : nil
        }

        /// Goes to the next cell, and past the last one starts a new row;
        /// with -1 goes back. False when the cursor is not in a table.
        @discardableResult
        private func moveCell(_ step: Int) -> Bool {
            guard let view, let here = place() else { return false }
            let table = here.table
            let offset = view.selectedRange.location - here.line.location
            var row = here.row
            var cell = (here.cells.firstIndex { offset <= Int($0.to) } ?? here.cells.count - 1) + step
            // Off the end of a row: on to the next one, over the line of dashes.
            while cell < 0 || cell >= table.rows[row].count {
                row += step
                if row == 1 { row += step }
                if row < 0 { return true }
                if row >= table.rows.count {
                    guard let last = line(Int(table.line) + table.rows.count - 1) else { return true }
                    let end = NSMaxRange(last)
                    edit(NSRange(location: end, length: 0), "\n" + tableRow(columns: UInt32(table.rows[0].count)), cursor: end + 3)
                    return true
                }
                cell = step > 0 ? 0 : table.rows[row].count - 1
            }
            guard let target = line(Int(table.line) + row) else { return true }
            view.selectedRange = NSRange(location: target.location + Int(table.rows[row][cell].textTo), length: 0)
            view.scrollRangeToVisible(view.selectedRange)
            return true
        }

        /// Enter in a table starts a new row below rather than breaking the
        /// row in two. In a last row that is still empty it ends the table.
        @discardableResult
        private func newTableRow() -> Bool {
            guard let view, let here = place(), view.selectedRange.location != here.line.location else { return false }
            let table = here.table
            let blank = here.cells.allSatisfy { $0.textFrom == $0.textTo }
            if blank, here.row > 1, here.row == table.rows.count - 1 {
                edit(here.line, "", cursor: here.line.location)
                return true
            }
            // Under the heading, the new row goes below the line of dashes.
            guard let after = line(Int(table.line) + max(here.row, 1)) else { return false }
            let end = NSMaxRange(after)
            edit(NSRange(location: end, length: 0), "\n" + tableRow(columns: UInt32(table.rows[0].count)), cursor: end + 3)
            return true
        }

        /// A change the editor makes itself; it can be undone like typing.
        private func edit(_ range: NSRange, _ text: String, cursor: Int) {
            guard let view,
                  let from = view.position(from: view.beginningOfDocument, offset: range.location),
                  let to = view.position(from: from, offset: range.length),
                  let span = view.textRange(from: from, to: to) else { return }
            view.replace(span, withText: text)
            view.selectedRange = NSRange(location: cursor, length: 0)
            textViewDidChange(view)
            view.scrollRangeToVisible(view.selectedRange)
        }

        // ------------------------------------------- formatting and links

        private static let slash = try! NSRegularExpression(pattern: #"/[\w ]*$"#)
        private static let openLink = try! NSRegularExpression(pattern: #"\[\[[^\[\]\n\x{FFFC}]*$"#)

        /// What was typed on the cursor's line since the last match of
        /// `pattern`, if that reaches up to the cursor.
        private func typed(_ pattern: NSRegularExpression) -> NSRange? {
            guard let view, view.selectedRange.length == 0 else { return nil }
            let text = view.text as NSString
            let cursor = view.selectedRange.location
            let start = text.lineRange(for: NSRange(location: cursor, length: 0)).location
            return pattern.firstMatch(in: view.text, range: NSRange(location: start, length: cursor - start))?.range
        }

        /// The "/" before the cursor and what follows it, when that asks for
        /// a command: at the start of a line or after a space.
        private func slash() -> (range: NSRange, commands: [SlashCommand])? {
            guard let view, let range = typed(Self.slash) else { return nil }
            let text = view.text as NSString
            if range.location > 0, let before = Unicode.Scalar(text.character(at: range.location - 1)), !CharacterSet.whitespacesAndNewlines.contains(before) { return nil }
            let word = text.substring(with: NSRange(location: range.location + 1, length: range.length - 1)).trimmingCharacters(in: .whitespaces).lowercased()
            let commands = SlashCommand.all.filter { word.isEmpty || $0.label.lowercased().contains(word) }
            return commands.isEmpty ? nil : (range, commands)
        }

        private func run(_ command: SlashCommand) {
            guard let view else { return }
            let selected = view.selectedRange
            if selected.length > 0, !command.after.isEmpty {
                // Around what is selected, which stays selected.
                edit(NSRange(location: NSMaxRange(selected), length: 0), command.after, cursor: NSMaxRange(selected))
                edit(NSRange(location: selected.location, length: 0), command.before, cursor: selected.location)
                view.selectedRange = NSRange(location: selected.location + (command.before as NSString).length, length: selected.length)
                return
            }
            // The slash and what was typed after it go.
            let typed = slash()?.range ?? NSRange(location: view.selectedRange.location, length: 0)
            let start = typed.location
            let text = view.text as NSString
            if command.picture {
                edit(typed, "", cursor: start)
                adding?.choose()
            } else if command.noteLink {
                edit(typed, "[[", cursor: start + 2)
            } else if command.table {
                // A table starts on a line of its own; the cursor goes to its first cell.
                let lead = start > text.lineRange(for: NSRange(location: start, length: 0)).location ? "\n" : ""
                edit(typed, lead + tableSkeleton(columns: 2), cursor: start + (lead as NSString).length + 2)
            } else if let prefix = command.prefix {
                let line = text.lineRange(for: NSRange(location: start, length: 0))
                // Replace a heading, list or quote mark the line already has.
                let existing = SlashCommand.mark.firstMatch(in: view.text, range: line)?.range.length ?? 0
                let end = min(line.location + existing, start)
                edit(typed, "", cursor: start)
                edit(NSRange(location: line.location, length: end - line.location), prefix, cursor: start + (prefix as NSString).length - (end - line.location))
            } else {
                let anchor = start + (command.before as NSString).length
                edit(typed, command.before + command.sample + command.after, cursor: anchor)
                view.selectedRange = NSRange(location: anchor, length: (command.sample as NSString).length)
            }
        }

        /// Remembers where the cursor is, for a picture that is on its way.
        /// Gives the ticket that `insert` takes: by the time the picture has
        /// been sent, the cursor may be anywhere.
        private func remember() -> Int? {
            guard let view else { return nil }
            tickets += 1
            places[tickets] = NSMaxRange(view.selectedRange)
            return tickets
        }

        /// Puts a picture that was added, given as its Markdown, where its
        /// ticket's place is by now, or at the cursor without one. The
        /// cursor stays where it is, and goes after the picture only when
        /// it was at that place. False without an editor, and for what is
        /// no picture.
        ///
        /// Always by `pictureStep`, never as text that is turned into the
        /// picture afterwards, which would forget all that could be undone
        /// (`linkify`). While a character is being composed the text is not
        /// to be changed under it, so a picture that arrives then waits for
        /// that to be done; its place moves with the text meanwhile, like
        /// that of one still on its way.
        private func insert(_ text: String, at ticket: Int?) -> Bool {
            guard let view else { return false }
            let marks = Self.marks(in: text)
            guard marks.count == 1, marks[0].range.length == (text as NSString).length,
                  let picture = marks[0].mark as? NotePicture else { return false }
            if view.markedTextRange != nil || !arrived.isEmpty {
                // Behind those that wait already: in the order they came.
                arrived.append((picture: picture, ticket: ticket))
                arrivedSoon()
            } else {
                land(picture, at: ticket)
            }
            return true
        }

        /// Puts a picture in now, as a step of its own.
        private func land(_ picture: NotePicture, at ticket: Int?) {
            guard let view else { return }
            let at = min(ticket.flatMap { places[$0] } ?? NSMaxRange(view.selectedRange), view.textStorage.length)
            pictureStep(PictureStep(picture, at: at, ticket: ticket))
            textViewDidChange(view)
            view.scrollRangeToVisible(view.selectedRange)
        }

        /// Sees to it that the pictures that wait for a character to be
        /// composed go in once that is done: asked whenever the text or the
        /// cursor changed, and when the keyboard went. In a later turn of
        /// the main thread, so that the picture is a step to undo apart
        /// from the typing that ended the composing.
        private func arrivedSoon() {
            guard !landingSoon, !arrived.isEmpty, let view, view.markedTextRange == nil else { return }
            landingSoon = true
            DispatchQueue.main.async { [weak self] in self?.landArrived() }
        }

        /// Puts in the first picture that waits, unless a character is
        /// being composed again. The change it makes asks for the next
        /// (`textViewDidChange`): one in a turn, each a step of its own.
        private func landArrived() {
            landingSoon = false
            guard let view, view.markedTextRange == nil, !arrived.isEmpty else { return }
            let next = arrived.removeFirst()
            land(next.picture, at: next.ticket)
        }

        /// The editor is going away, with the note closed. Pictures that
        /// still wait for a character to be composed go in now, so that
        /// none is missing from the text without a word: what was being
        /// composed is taken as it stands, as it is when the keyboard goes.
        func leave() {
            guard let view, !arrived.isEmpty else { return }
            view.unmarkText()
            guard view.markedTextRange == nil else { return }
            let waiting = arrived
            arrived = []
            for next in waiting { land(next.picture, at: next.ticket) }
        }

        /// Adds a picture to the text, or takes it out again: a step of its
        /// own that can be undone and done again like typing, with what was
        /// typed before it still there to be undone after. For that the
        /// picture goes in as the picture, not as its Markdown first:
        /// turning text into a picture is a change the view knows no way
        /// back from, and all that could be undone is forgotten with it
        /// (`linkify`).
        ///
        /// Taking it out looks for the picture itself, wherever it is by
        /// then, and not for a place: a place is only good for as long as
        /// nothing before it has changed.
        private func pictureStep(_ step: PictureStep) {
            guard let view else { return }
            let storage = view.textStorage
            var cursor = view.selectedRange.location
            let back: PictureStep
            if let at = step.at {
                var place = min(max(at, 0), storage.length)
                // Never inside a character made of several, as an emoji is.
                if place > 0, place < storage.length {
                    place = (storage.string as NSString).rangeOfComposedCharacterSequence(at: place).location
                }
                // Done again after it was undone, it goes before the same
                // pictures still on their way as the first time (`movePlaces`).
                landing = step.ticket
                storage.replaceCharacters(in: NSRange(location: place, length: 0), with: NSAttributedString(attachment: step.picture))
                landing = nil
                if cursor >= place { cursor += 1 }
                back = PictureStep(step.picture, at: nil, ticket: step.ticket)
            } else {
                var found: Int?
                storage.enumerateAttribute(.attachment, in: NSRange(location: 0, length: storage.length)) { value, part, stop in
                    if (value as? NotePicture) === step.picture {
                        found = part.location
                        stop.pointee = true
                    }
                }
                // Not there any more: nothing to take out, and nothing to put back.
                guard let found else { return }
                storage.deleteCharacters(in: NSRange(location: found, length: 1))
                if cursor > found { cursor -= 1 }
                back = PictureStep(step.picture, at: found, ticket: step.ticket)
            }
            view.selectedRange = NSRange(location: min(cursor, storage.length), length: 0)
            // Registered while a step is being undone, this is what does it
            // again. The note is saved by what watches the text (`textStorage`).
            view.undoManager?.registerUndo(withTarget: view, selector: #selector(EditorTextView.stepPicture(_:)), object: back)
        }

        /// Puts a link to the note in place of the "[[" and what was typed after it.
        private func link(to id: String?) {
            guard let view, let id, var typed = typed(Self.openLink) else { return }
            let text = view.text as NSString
            if NSMaxRange(typed) + 2 <= text.length, text.substring(with: NSRange(location: NSMaxRange(typed), length: 2)) == "]]" { typed.length += 2 }
            // As text first; the change that follows shows it by title.
            edit(typed, "[[\(id)]]", cursor: typed.location + NoteLink.length)
        }

        /// The notes or commands that fit what is being typed after a
        /// "[[" or a "/", and where that starts.
        private func offer() -> (at: Int, items: [EditorBar.Item])? {
            guard let view else { return nil }
            if let typed = typed(Self.openLink) {
                // After "[[": the other notes by title; choosing one links to it.
                let word = (view.text as NSString).substring(with: NSRange(location: typed.location + 2, length: typed.length - 2)).trimmingCharacters(in: .whitespaces)
                let targets = links.targets()
                var items = targets.filter { word.isEmpty || $0.title.localizedCaseInsensitiveContains(word) }.prefix(20).map { target in
                    EditorBar.Item(title: target.title, image: "link") { [weak self] in self?.link(to: target.id) }
                }
                if !word.isEmpty, !targets.contains(where: { $0.title.caseInsensitiveCompare(word) == .orderedSame }) {
                    items.append(.init(title: "New note “\(word)”", image: "plus") { [weak self] in self?.link(to: self?.links.create(word)) })
                }
                return items.isEmpty ? nil : (typed.location, Array(items))
            }
            if let slash = slash(), slash.range.length > 1 || place() == nil {
                return (slash.range.location, slash.commands.map { command in EditorBar.Item(title: command.label) { [weak self] in self?.run(command) } })
            }
            return nil
        }

        /// The row of helpers: what helps where the cursor is. On a hardware
        /// keyboard the formatting has its shortcuts and a table its Tab and
        /// Return, so the row only comes up with what fits a "/" or a "[[".
        private func updateBar() {
            guard let view else { return }
            let keys = hardwareKeys
            var items: [EditorBar.Item] = []
            var found = offer()
            if found?.at == nil { dismissed = nil }
            if found?.at == dismissed { found = nil }
            if let found {
                items = found.items
            } else if keys, pane?.barBelow == true {
                items = []
            } else if place() != nil {
                items = [
                    .init(title: "Previous cell", image: "arrow.left.to.line") { [weak self] in self?.moveCell(-1) },
                    .init(title: "Next cell", image: "arrow.right.to.line") { [weak self] in self?.moveCell(1) },
                    .init(title: "New row", image: "plus") { [weak self] in self?.newTableRow() },
                ]
            } else {
                items = SlashCommand.all.map { command in .init(title: command.label) { [weak self] in self?.run(command) } }
            }
            let choosing = keys && found != nil
            if !choosing || items.map(\.title) != offered.map(\.title) { chosen = 0 }
            offered = choosing ? items : []
            bar.canHide = !keys
            bar.show(items, chosen: choosing ? chosen : nil)
            // Under the text it is only there while the text is being edited.
            if let pane, pane.barBelow {
                let shows = view.isFirstResponder && !items.isEmpty
                if shows != pane.showsBar {
                    pane.showsBar = shows
                    pane.layoutIfNeeded()
                    if shows { view.scrollRangeToVisible(view.selectedRange) }
                }
            }
        }
    }
}

/// One step of adding a picture to a note's text, for the view's undo: the
/// picture, and where it goes in. Without a place, it comes out. The
/// `ticket` is the one it was added with, if any.
final class PictureStep: NSObject {
    let picture: NotePicture
    let at: Int?
    let ticket: Int?

    init(_ picture: NotePicture, at: Int?, ticket: Int?) {
        self.picture = picture
        self.at = at
        self.ticket = ticket
    }
}

/// Opens the search within a note from outside the editor.
final class NoteFind {
    weak var view: UITextView?

    func show() {
        guard let view else { return }
        view.becomeFirstResponder()
        view.findInteraction?.presentFindNavigator(showingReplace: false)
    }
}

/// The editor's text and, where the helpers are not on the keyboard, the
/// row of them under it.
final class EditorPane: UIView {
    let text = EditorTextView()
    let bar = EditorBar()
    /// Whether the helpers go under the text rather than on the keyboard.
    let barBelow: Bool
    private var barHeight: NSLayoutConstraint?

    var showsBar = false {
        didSet {
            bar.isHidden = !showsBar
            barHeight?.constant = showsBar ? 48 : 0
        }
    }

    init(barBelow: Bool) {
        self.barBelow = barBelow
        super.init(frame: .zero)
        text.translatesAutoresizingMaskIntoConstraints = false
        addSubview(text)
        var bottom = text.bottomAnchor.constraint(equalTo: bottomAnchor)
        if barBelow {
            bar.translatesAutoresizingMaskIntoConstraints = false
            bar.isHidden = true
            addSubview(bar)
            let height = bar.heightAnchor.constraint(equalToConstant: 0)
            barHeight = height
            bottom = text.bottomAnchor.constraint(equalTo: bar.topAnchor)
            NSLayoutConstraint.activate([
                height,
                bar.leadingAnchor.constraint(equalTo: leadingAnchor),
                bar.trailingAnchor.constraint(equalTo: trailingAnchor),
                bar.bottomAnchor.constraint(equalTo: bottomAnchor),
            ])
        }
        NSLayoutConstraint.activate([
            text.topAnchor.constraint(equalTo: topAnchor),
            text.leadingAnchor.constraint(equalTo: leadingAnchor),
            text.trailingAnchor.constraint(equalTo: trailingAnchor),
            bottom,
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not used")
    }
}

/// A text view that says when its width changes, and that takes the
/// formatting shortcuts of a hardware keyboard.
final class EditorTextView: UITextView {
    var resized: () -> Void = {}
    /// The note's text in a range of what is shown, links as their ids.
    var plain: (NSRange) -> String = { _ in "" }
    /// Runs the formatting command with this label.
    var format: (String) -> Void = { _ in }
    /// Whether notes or commands are on offer for Return to choose from.
    var choosing: () -> Bool = { false }
    var inTable: () -> Bool = { false }
    /// Shift-Tab: the offer or the table cell before.
    var back: () -> Void = {}
    /// Escape: sends the offers away.
    var escape: () -> Void = {}
    /// Takes a picture that is pasted; nil where the editor keeps none.
    var pastePicture: ((Data) -> Void)?
    /// Undoes or redoes the adding of a picture; set by the editor.
    var pictureStep: (PictureStep) -> Void = { _ in }
    private var width: CGFloat = 0
    /// How wide a line of text can be.
    var room: CGFloat { bounds.width - textContainerInset.left - textContainerInset.right - 2 * textContainer.lineFragmentPadding }

    // Holding Command lists these by name.
    private static let shortcuts: [UIKeyCommand] = SlashCommand.all.compactMap { command in
        guard let key = command.key else { return nil }
        let shortcut = UIKeyCommand(title: command.label, action: #selector(EditorTextView.runShortcut(_:)), input: key, modifierFlags: command.with.union(.command), propertyList: command.label)
        shortcut.wantsPriorityOverSystemBehavior = true
        return shortcut
    }

    override var keyCommands: [UIKeyCommand]? {
        var commands = Self.shortcuts
        let choosing = choosing()
        if choosing || inTable() {
            let back = UIKeyCommand(input: "\t", modifierFlags: .shift, action: #selector(runBack))
            back.wantsPriorityOverSystemBehavior = true
            commands.append(back)
        }
        if choosing {
            let escape = UIKeyCommand(input: UIKeyCommand.inputEscape, modifierFlags: [], action: #selector(runEscape))
            escape.wantsPriorityOverSystemBehavior = true
            commands.append(escape)
        }
        return commands + (super.keyCommands ?? [])
    }

    @objc func runShortcut(_ sender: UIKeyCommand) {
        if let label = sender.propertyList as? String { format(label) }
    }

    @objc func runBack() {
        back()
    }

    @objc func runEscape() {
        escape()
    }

    /// What the undo manager calls to undo or redo the adding of a picture.
    @objc func stepPicture(_ step: Any?) {
        if let step = step as? PictureStep { pictureStep(step) }
    }

    // Copied text carries its links as the note's text has them.
    override func copy(_ sender: Any?) {
        if selectedRange.length > 0 { UIPasteboard.general.string = plain(selectedRange) }
    }

    // A copied picture can be pasted, where there is no text to paste.
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(paste(_:)), pastePicture != nil, UIPasteboard.general.hasImages { return true }
        return super.canPerformAction(action, withSender: sender)
    }

    // Text that comes with a picture of itself, as from a spreadsheet, is
    // pasted as the text it is.
    override func paste(_ sender: Any?) {
        let board = UIPasteboard.general
        if let pastePicture, board.hasImages, !board.hasStrings, let picture = Self.picture(on: board) {
            pastePicture(picture)
        } else {
            super.paste(sender)
        }
    }

    /// The picture that was copied, as it was copied where that is known.
    private static func picture(on board: UIPasteboard) -> Data? {
        for kind in [UTType.png, .jpeg, .gif, .webP, .heic] {
            if let data = board.data(forPasteboardType: kind.identifier) { return data }
        }
        return board.image?.pngData()
    }

    override func cut(_ sender: Any?) {
        guard selectedRange.length > 0, let selected = selectedTextRange else { return }
        copy(sender)
        replace(selected, withText: "")
        delegate?.textViewDidChange?(self)
    }

    override func traitCollectionDidChange(_ previous: UITraitCollection?) {
        super.traitCollectionDidChange(previous)
        if previous?.userInterfaceStyle != traitCollection.userInterfaceStyle { resized() }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if bounds.width != width {
            width = bounds.width
            resized()
        }
    }
}

/// The row of buttons above the keyboard.
final class EditorBar: UIInputView {
    struct Item {
        let title: String
        var image: String?
        let action: () -> Void
    }

    var hide: () -> Void = {}
    /// Whether there is a keyboard on the screen to hide.
    var canHide = true {
        didSet { close.isHidden = !canHide }
    }
    private let scroll = UIScrollView()
    private let stack = UIStackView()
    private var close = UIButton()
    private var shown: [String] = []

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: 320, height: 48), inputViewStyle: .keyboard)
        scroll.showsHorizontalScrollIndicator = false
        stack.axis = .horizontal
        stack.spacing = 8
        var down = UIButton.Configuration.plain()
        down.image = UIImage(systemName: "keyboard.chevron.compact.down")
        close = UIButton(configuration: down, primaryAction: UIAction { [weak self] _ in self?.hide() })
        close.accessibilityLabel = "Hide keyboard"
        close.tintColor = .mysync
        close.setContentHuggingPriority(.required, for: .horizontal)
        close.setContentCompressionResistancePriority(.required, for: .horizontal)
        for view in [scroll, stack, close] { view.translatesAutoresizingMaskIntoConstraints = false }
        scroll.addSubview(stack)
        addSubview(scroll)
        addSubview(close)
        NSLayoutConstraint.activate([
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor),
            scroll.topAnchor.constraint(equalTo: topAnchor),
            scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            scroll.trailingAnchor.constraint(equalTo: close.leadingAnchor),
            close.trailingAnchor.constraint(equalTo: safeAreaLayoutGuide.trailingAnchor, constant: -4),
            close.centerYAnchor.constraint(equalTo: centerYAnchor),
            stack.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor, constant: 12),
            stack.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor, constant: -12),
            stack.centerYAnchor.constraint(equalTo: scroll.centerYAnchor),
            scroll.contentLayoutGuide.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not used")
    }

    /// Shows these buttons; `chosen` is the one marked as what Return takes.
    func show(_ items: [Item], chosen: Int? = nil) {
        // The same buttons again: leave them, so that a tap in progress lands.
        let showing = items.map(\.title) + [chosen.map(String.init) ?? ""]
        if showing == shown { return }
        shown = showing
        stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
        for (index, item) in items.enumerated() {
            var look = index == chosen ? UIButton.Configuration.filled() : UIButton.Configuration.gray()
            look.title = item.title
            look.image = item.image.flatMap { UIImage(systemName: $0) }
            look.imagePadding = 5
            look.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(scale: .small)
            look.cornerStyle = .capsule
            look.buttonSize = .small
            if index == chosen {
                look.baseBackgroundColor = .mysync
                look.baseForegroundColor = .white
            } else {
                look.baseForegroundColor = .mysync
            }
            stack.addArrangedSubview(UIButton(configuration: look, primaryAction: UIAction { _ in item.action() }))
        }
        // The marked one is always in sight.
        layoutIfNeeded()
        if let chosen, stack.arrangedSubviews.indices.contains(chosen) {
            scroll.scrollRectToVisible(stack.arrangedSubviews[chosen].frame.insetBy(dx: -12, dy: 0), animated: false)
        }
    }
}
