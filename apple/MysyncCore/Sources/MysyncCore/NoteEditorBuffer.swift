/// The last plain text actually displayed or submitted by one editor.
/// SwiftUI can render several keystrokes together, or publish a sync result
/// before the text view has displayed it. Neither changes what the user edited.
public struct NoteEditorBuffer {
    public private(set) var shown = ""

    public init() {}

    /// A character change (including Find and Replace) can precede its
    /// delegate callback. Leave it in place until the editor submits it.
    public mutating func display(_ incoming: String, over current: String) -> Bool {
        guard current == shown, incoming != current else { return false }
        shown = incoming
        return true
    }

    /// Advance before calling into the model, which may trigger a refresh.
    public mutating func edited(to text: String) -> String? {
        guard text != shown else { return nil }
        let previous = shown
        shown = text
        return previous
    }
}
