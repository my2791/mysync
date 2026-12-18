import XCTest
import MysyncCore

final class NoteEditorBufferTests: XCTestCase {
    func testSeveralKeystrokesBeforeOneRender() throws {
        let replica = try Replica(masterKey: String(repeating: "A", count: 43), records: [])
        let id = try replica.createNote(title: "Plan", text: "I", tags: [], now: 1)
        var buffer = NoteEditorBuffer()
        XCTAssertTrue(buffer.display("I", over: ""))

        // No intervening SwiftUI renders. Using "I" as the base for all
        // three edits would create two conflict copies on this device.
        for text in ["I w", "I wr", "I wrote"] {
            let shown = try XCTUnwrap(buffer.edited(to: text))
            XCTAssertEqual(try replica.typeNote(id: id, shown: shown, typed: text, now: 2), text)
            XCTAssertNil(buffer.edited(to: text))
        }
        XCTAssertEqual(replica.notes().map(\.text), ["I wrote"])
    }

    func testRefreshBetweenStorageChangeAndDelegateCallback() throws {
        var buffer = NoteEditorBuffer()
        XCTAssertTrue(buffer.display("one", over: ""))
        XCTAssertFalse(buffer.display("one", over: "one!"))
        XCTAssertFalse(buffer.display("two", over: "one!"))
        XCTAssertEqual(buffer.edited(to: "one!"), "one")
        XCTAssertTrue(buffer.display("one!\ntwo", over: "one!"))
        XCTAssertEqual(buffer.edited(to: "one!!\ntwo"), "one!\ntwo")
    }
}
