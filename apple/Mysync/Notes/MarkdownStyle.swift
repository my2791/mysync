import MysyncCore
import UIKit

/// How Markdown looks in the editor. The text stays the Markdown it is: this
/// only sets fonts and colours on it, as the web app's editor does. Where the
/// tables and their cells are is the core's to say.
enum MarkdownStyle {
    private static let accent = UIColor.mysync
    private static let muted = UIColor.secondaryLabel

    private static var size: CGFloat { UIFont.preferredFont(forTextStyle: .body).pointSize }
    static var body: UIFont { .systemFont(ofSize: size) }
    private static var mono: UIFont { .monospacedSystemFont(ofSize: size * 0.9, weight: .regular) }
    private static var tableFont: UIFont { .monospacedSystemFont(ofSize: size * 0.82, weight: .regular) }
    private static var tableHead: UIFont { .monospacedSystemFont(ofSize: size * 0.82, weight: .bold) }

    /// What freshly typed text looks like until the next styling.
    static var typing: [NSAttributedString.Key: Any] {
        [.font: body, .foregroundColor: UIColor.label, .paragraphStyle: paragraph]
    }

    private static let paragraph: NSParagraphStyle = {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 4
        return style
    }()

    private static let styled: [NSAttributedString.Key] = [.font, .foregroundColor, .paragraphStyle, .kern, .strikethroughStyle, .backgroundColor]

    private static func regex(_ pattern: String) -> NSRegularExpression {
        // The patterns are fixed, so this cannot fail.
        try! NSRegularExpression(pattern: pattern)
    }

    private static let fence = regex(#"^\s*(```|~~~)"#)
    private static let heading = regex(#"^(#{1,6})\s+\S"#)
    private static let quote = regex(#"^\s*>"#)
    private static let rule = regex(#"^\s*(-{3,}|\*{3,}|_{3,})\s*$"#)
    private static let listMark = regex(#"^\s*(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?"#)
    private static let code = regex(#"`[^`\n]+`"#)
    private static let bold = regex(#"(\*\*|__)(?=\S)(.+?)(?<=\S)\1"#)
    private static let italic = regex(#"(?<![\*\w\\])([*_])(?=[^\s*_])([^*_\n]+?)(?<=[^\s*_])\1(?![\*\w])"#)
    private static let strike = regex(#"~~(?=\S)(.+?)(?<=\S)~~"#)
    private static let link = regex(#"\[[^\]\n]+\]\([^)\s]+\)"#)
    private static let url = regex(#"https?://[^\s<>)\]]+"#)

    /// The lines as the core counts them: split at every line feed.
    static func lines(of text: NSString) -> [NSRange] {
        var lines: [NSRange] = []
        var start = 0
        while start <= text.length {
            let feed = text.range(of: "\n", range: NSRange(location: start, length: text.length - start))
            let end = feed.location == NSNotFound ? text.length : feed.location
            lines.append(NSRange(location: start, length: end - start))
            start = end + 1
        }
        return lines
    }

    /// What a part of the text was last made to look like. Kept with the
    /// text, because the system puts fonts of its own in for emoji and other
    /// scripts: what is set there is not always what was asked for.
    private static let look = NSAttributedString.Key("xyz.matasci.mynotes.look")

    /// To be called for characters that are new: they can come with the look
    /// of the ones beside them, in the system's font for those.
    static func forget(_ storage: NSTextStorage, _ range: NSRange) {
        storage.removeAttribute(look, range: range)
    }

    /// Sets the look of everything in `storage`, which is shown `width` wide.
    /// Changes no character, and touches only the parts that are to look
    /// different: what is touched is laid out anew, and a text laid out anew
    /// from end to end at every key does not stay still on the screen.
    static func apply(to storage: NSTextStorage, tables: [TextTable], width: CGFloat) {
        let wanted = NSMutableAttributedString(string: storage.string)
        style(wanted, tables: tables, width: width)
        var changes: [(NSRange, [NSAttributedString.Key: Any])] = []
        wanted.enumerateAttributes(in: NSRange(location: 0, length: wanted.length)) { new, range, _ in
            storage.enumerateAttribute(look, in: range) { old, part, _ in
                if (old as? NSDictionary)?.isEqual(to: new) != true { changes.append((part, new)) }
            }
        }
        if changes.isEmpty { return }
        storage.beginEditing()
        for (range, new) in changes {
            for key in styled where new[key] == nil { storage.removeAttribute(key, range: range) }
            storage.addAttributes(new, range: range)
            storage.addAttribute(look, value: new as NSDictionary, range: range)
        }
        storage.endEditing()
    }

    private static func style(_ storage: NSMutableAttributedString, tables: [TextTable], width: CGFloat) {
        let text = storage.string as NSString
        storage.addAttributes(typing, range: NSRange(location: 0, length: text.length))

        let lines = lines(of: text)

        var tableLines = Set<Int>()
        let character = ("0" as NSString).size(withAttributes: [.font: tableFont]).width
        for table in tables {
            let rows = table.rows.enumerated().filter { Int(table.line) + $0.offset < lines.count }
            // Lined up, a table that is wider than the screen would wrap in
            // the middle of its cells: that one is left as it is typed.
            let widest = rows.map { lines[Int(table.line) + $0.offset].length + $0.element.reduce(0) { $0 + Int($1.pad) } }.max() ?? 0
            let pad = CGFloat(widest) * character <= width ? character : 0
            for (row, cells) in rows {
                let index = Int(table.line) + row
                tableLines.insert(index)
                styleTableRow(storage, line: lines[index], row: row, cells: cells, pad: pad)
            }
        }

        var fenced = false
        for (index, line) in lines.enumerated() where !tableLines.contains(index) && line.length > 0 {
            if fence.firstMatch(in: storage.string, range: line) != nil {
                fenced.toggle()
                storage.addAttributes([.font: mono, .foregroundColor: muted], range: line)
            } else if fenced {
                storage.addAttribute(.font, value: mono, range: line)
            } else {
                styleLine(storage, line: line)
            }
        }
    }

    private static func styleLine(_ storage: NSMutableAttributedString, line: NSRange) {
        let string = storage.string
        if let match = heading.firstMatch(in: string, range: line) {
            let marks = match.range(at: 1)
            let scale: CGFloat = marks.length == 1 ? 1.5 : marks.length == 2 ? 1.3 : 1.1
            storage.addAttribute(.font, value: UIFont.systemFont(ofSize: size * scale, weight: .bold), range: line)
            storage.addAttribute(.foregroundColor, value: muted, range: marks)
        } else if quote.firstMatch(in: string, range: line) != nil {
            storage.addAttribute(.foregroundColor, value: muted, range: line)
        } else if rule.firstMatch(in: string, range: line) != nil {
            storage.addAttribute(.foregroundColor, value: muted, range: line)
            return
        } else if let match = listMark.firstMatch(in: string, range: line) {
            storage.addAttribute(.foregroundColor, value: muted, range: match.range)
        }

        // Code first: nothing inside it is bold, italic or a link.
        var taken: [NSRange] = []
        for match in code.matches(in: string, range: line) {
            taken.append(match.range)
            storage.addAttributes([.font: mono, .backgroundColor: UIColor.secondarySystemFill], range: match.range)
        }
        let free = { (range: NSRange) in !taken.contains { NSIntersectionRange($0, range).length > 0 } }
        for match in link.matches(in: string, range: line) + url.matches(in: string, range: line) where free(match.range) {
            storage.addAttribute(.foregroundColor, value: accent, range: match.range)
        }
        for match in bold.matches(in: string, range: line) where free(match.range) {
            addTrait(.traitBold, storage, match.range)
            mute(storage, match.range, marks: 2)
        }
        for match in italic.matches(in: string, range: line) where free(match.range) {
            addTrait(.traitItalic, storage, match.range)
            mute(storage, match.range, marks: 1)
        }
        for match in strike.matches(in: string, range: line) where free(match.range) {
            storage.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: match.range)
            mute(storage, match.range, marks: 2)
        }
    }

    /// A table row in a fixed-width type, each cell followed by the room its
    /// column needs to line up. The room is spacing, not text.
    private static func styleTableRow(_ storage: NSMutableAttributedString, line: NSRange, row: Int, cells: [TableCell], pad: CGFloat) {
        let font = row == 0 ? tableHead : tableFont
        storage.addAttribute(.font, value: font, range: line)
        if row == 1 { storage.addAttribute(.foregroundColor, value: muted, range: line) }
        let pipe = { (at: Int) in
            let range = NSRange(location: line.location + at, length: 1)
            if at >= 0, at < line.length, (storage.string as NSString).substring(with: range) == "|" {
                storage.addAttribute(.foregroundColor, value: UIColor.tertiaryLabel, range: range)
            }
        }
        if let first = cells.first { pipe(Int(first.from) - 1) }
        for cell in cells {
            pipe(Int(cell.to))
            let last = Int(cell.to) - 1
            if cell.pad > 0, pad > 0, last >= 0, last < line.length {
                storage.addAttribute(.kern, value: CGFloat(cell.pad) * pad, range: NSRange(location: line.location + last, length: 1))
            }
        }
    }

    private static func addTrait(_ trait: UIFontDescriptor.SymbolicTraits, _ storage: NSMutableAttributedString, _ range: NSRange) {
        storage.enumerateAttribute(.font, in: range) { value, part, _ in
            guard let font = value as? UIFont,
                  let descriptor = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(trait)) else { return }
            storage.addAttribute(.font, value: UIFont(descriptor: descriptor, size: font.pointSize), range: part)
        }
    }

    /// Greys the marks at both ends of a match, such as the `**` of bold.
    private static func mute(_ storage: NSMutableAttributedString, _ range: NSRange, marks: Int) {
        storage.addAttribute(.foregroundColor, value: muted, range: NSRange(location: range.location, length: marks))
        storage.addAttribute(.foregroundColor, value: muted, range: NSRange(location: NSMaxRange(range) - marks, length: marks))
    }
}
