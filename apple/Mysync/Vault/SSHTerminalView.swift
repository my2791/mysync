import SwiftTerm
import SwiftUI
import UIKit

/// The terminal a shell shows in: SwiftTerm's view, which draws what the
/// server sends and turns the keyboard (with a row of Esc, Ctrl, Tab and
/// arrows over it) into what a terminal sends. This file only ties it to
/// the shell (`SSHShell`); it is the one file that knows SwiftTerm.
struct SSHTerminalView: UIViewRepresentable {
    let shell: SSHShell

    func makeCoordinator() -> Wires { Wires(shell: shell) }

    func makeUIView(context: Context) -> UIView {
        let view = LocalSelectionTerminal(frame: .zero)
        // SwiftTerm preserves selection across feed and linefeed only when
        // taps stay local, even if the remote program requests mouse input.
        view.allowMouseReporting = false
        view.terminalDelegate = context.coordinator
        view.nativeBackgroundColor = .black
        view.nativeForegroundColor = UIColor(white: 0.92, alpha: 1)
        view.backgroundColor = .black
        // What the server sent before the view was there, and from now on.
        shell.show = { [weak view] bytes in view?.feed(byteArray: bytes[...]) }
        // The keyboard comes up by itself: a terminal is for typing.
        DispatchQueue.main.async { [weak view] in _ = view?.becomeFirstResponder() }

        // The terminal ends where the keyboard begins, and the keyboard
        // begins with the row of keys over it. With a keyboard attached to
        // an iPad that row is all there is of it, at the foot of the screen,
        // and the screen's own way of making room does not count it: the
        // last line lay under the row. The system's guide for the keyboard
        // does count it (and the home indicator, when there is no keyboard).
        let holder = UIView()
        holder.backgroundColor = .black
        view.translatesAutoresizingMaskIntoConstraints = false
        holder.addSubview(view)
        let toFoot = view.bottomAnchor.constraint(equalTo: holder.bottomAnchor)
        toFoot.priority = .defaultHigh
        NSLayoutConstraint.activate([
            view.topAnchor.constraint(equalTo: holder.topAnchor),
            view.leadingAnchor.constraint(equalTo: holder.leadingAnchor),
            view.trailingAnchor.constraint(equalTo: holder.trailingAnchor),
            view.bottomAnchor.constraint(lessThanOrEqualTo: holder.bottomAnchor),
            view.bottomAnchor.constraint(lessThanOrEqualTo: holder.keyboardLayoutGuide.topAnchor),
            toFoot,
        ])
        return holder
    }

    func updateUIView(_ view: UIView, context: Context) {}

    static func dismantleUIView(_ view: UIView, coordinator: Wires) {
        coordinator.shell.show = nil
    }

    private final class LocalSelectionTerminal: TerminalView {
        // SwiftTerm 1.11.2 still installs a competing pan recognizer when
        // tmux enables mouse mode, even with mouse reporting disabled.
        override func mouseModeChanged(source: Terminal) {}
    }

    /// What the terminal has to say, passed on to the shell.
    final class Wires: NSObject, TerminalViewDelegate {
        let shell: SSHShell

        init(shell: SSHShell) {
            self.shell = shell
        }

        func send(source: TerminalView, data: ArraySlice<UInt8>) {
            let bytes = Array(data)
            // The view calls on the main thread; said this way, the compiler knows too.
            DispatchQueue.main.async { [shell] in shell.type(bytes) }
        }

        func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
            DispatchQueue.main.async { [shell] in shell.resized(columns: newCols, rows: newRows) }
        }

        func setTerminalTitle(source: TerminalView, title: String) {}

        func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}

        func scrolled(source: TerminalView, position: Double) {}

        /// A link a program on the server marked as one: only web pages are opened.
        func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {
            guard let url = URL(string: link), url.scheme == "https" || url.scheme == "http" else { return }
            UIApplication.shared.open(url)
        }

        /// A server may ask to put text on the clipboard. It is not let: the
        /// clipboard is where passwords pass.
        func clipboardCopy(source: TerminalView, content: Data) {}

        func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
    }
}
