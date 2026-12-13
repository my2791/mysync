import XCTest
@testable import MysyncCore

final class MysyncCoreTests: XCTestCase {
    func testFileSizesAndEncryptedChunks() throws {
        let size: UInt64 = 200 * 1024 * 1024 * 1024 + 1
        let large = try FileUpload(size: size, mime: "")
        let manifest = try JSONSerialization.jsonObject(with: Data(large.manifest().utf8)) as? [String: Any]
        XCTAssertEqual(manifest?["size"] as? UInt64, size)
        XCTAssertThrowsError(try FileUpload(size: 256 * 1024 * 1024 * 1024 + 1, mime: ""))

        let upload = try FileUpload(size: 3, mime: "")
        let bytes = Data([1, 2, 3])
        let sealed = try upload.push(bytes: bytes)
        XCTAssertEqual(upload.lastHash()?.count, 64)
        let reader = try FileDownload(manifest: upload.manifest())
        XCTAssertEqual(try reader.read(index: 0, bytes: sealed), bytes)
        XCTAssertThrowsError(try reader.read(index: 1, bytes: sealed))
    }

    func testTextRulesAreTheCores() {
        XCTAssertEqual(serverUrl(text: " sync.example.org/ "), "https://sync.example.org")
        XCTAssertEqual(cleanTag(text: " #Shopping List "), "shopping-list")

        let tables = tableLayout(text: "intro\n\n|  | service |\n| --- | --- |\n| music | apple |")
        XCTAssertEqual(tables.count, 1)
        XCTAssertEqual(tables[0].line, 2)
        XCTAssertEqual(tables[0].rows.map(\.count), [2, 2, 2])
        XCTAssertEqual(tables[0].rows[0][0].pad, 5)
        XCTAssertEqual(tableRow(columns: 2), "|  |  |")
    }

    func testAnUnreachableServerIsNotAnError() async {
        let answer = await send(registrationRequest(server: "http://127.0.0.1:9"))
        XCTAssertEqual(answer.status, 0)
        XCTAssertFalse(registrationOpen(response: answer))
        XCTAssertThrowsError(try check(response: answer)) { error in
            guard case let MysyncError.Failed(_, message, unreachable, _, _) = error else { return XCTFail("\(error)") }
            XCTAssertTrue(unreachable)
            XCTAssertEqual(message, "The server cannot be reached.")
        }
    }

    /// The whole life of an account, against a real server: set
    /// MYSYNC_TEST_SERVER to the address of one that takes new accounts.
    func testTwoDevicesAgainstARealServer() async throws {
        guard let server = ProcessInfo.processInfo.environment["MYSYNC_TEST_SERVER"] else {
            throw XCTSkip("MYSYNC_TEST_SERVER is not set")
        }
        let username = "swift\(UInt32.random(in: 0 ..< .max))"
        let password = "correct horse battery staple"

        let registered = await send(try registerRequest(server: server, username: username, password: password))
        try check(response: registered)

        // A wrong password is told apart from a server that is away.
        do {
            _ = try await signIn(server, username, "not the password")
            XCTFail("signed in with a wrong password")
        } catch let MysyncError.Failed(status, _, unreachable, _, _) {
            XCTAssertEqual(status, 401)
            XCTAssertFalse(unreachable)
        }

        let phone = try await signIn(server, username, password)
        let laptop = try await signIn(server, username, password)
        XCTAssertEqual(phone.masterKey, laptop.masterKey)

        // What the phone stores, as an app would keep it on disk.
        var disk: [String: String] = [:]
        func store(_ replica: Replica) throws {
            for change in try replica.drainPersist() { disk[change.key] = change.value }
        }

        let onPhone = try Replica(masterKey: phone.masterKey, records: [])
        let id = try onPhone.createNote(title: "Plan", text: "one", tags: ["Home"].map { cleanTag(text: $0) }, now: now())
        let other = try onPhone.createNote(title: "Other", text: "| a | b |\n| - | - |", tags: [], now: now())
        try store(onPhone)
        XCTAssertEqual(onPhone.unsent(), 2)
        try await sync(Session(info: phone), onPhone)
        try store(onPhone)
        XCTAssertEqual(onPhone.unsent(), 0)

        // The laptop gets the notes, edits one and bins the other.
        let onLaptop = try Replica(masterKey: laptop.masterKey, records: [])
        try await sync(Session(info: laptop), onLaptop)
        XCTAssertEqual(Set(onLaptop.notes().map(\.title)), ["Plan", "Other"])
        XCTAssertTrue(try onLaptop.editNote(id: id, title: nil, text: "two", tags: nil, now: now()))
        try onLaptop.trash(id: other, now: now())
        let query = #"{"kind":"group","op":"and","items":[{"kind":"cond","field":"tag","value":"home"}]}"#
        _ = try onLaptop.saveView(id: nil, name: "At home", queryJson: query, now: now())
        try await sync(Session(info: laptop), onLaptop)

        // The phone is started again from what it stored, and catches up.
        let restarted = try Replica(masterKey: phone.masterKey, records: disk.map { StoredRecord(key: $0.key, value: $0.value) })
        XCTAssertEqual(restarted.notes().count, 2)
        let outcome = try await sync(Session(info: phone), restarted)
        XCTAssertTrue(outcome.changed.contains(id))
        XCTAssertEqual(restarted.note(id: id)?.text, "two")
        XCTAssertEqual(restarted.notes().map(\.id), [id])
        XCTAssertEqual(restarted.bin().map(\.id), [other])
        XCTAssertEqual(restarted.tags(), [TagCount(tag: "home", count: 1)])
        let views = restarted.views()
        XCTAssertEqual(views.map(\.name), ["At home"])
        XCTAssertEqual(views[0].count, 1)
        XCTAssertEqual(views[0].description, "tag: home")
        XCTAssertEqual(try restarted.matching(queryJson: views[0].queryJson ?? ""), [id])
        // A search can count a note's tags and the characters of its title.
        let counting = #"{"kind":"group","op":"and","items":[{"kind":"cond","field":"tagcount","cmp":"ge","value":"1"},{"kind":"cond","field":"titlelength","cmp":"lt","value":"1000"}]}"#
        XCTAssertEqual(try restarted.matching(queryJson: counting), [id])
        XCTAssertEqual(try describeQuery(queryJson: counting).description, "tags ≥ 1 AND title length < 1000")

        // The server kept both versions of the edited note.
        let session = Session(info: phone)
        let answer = await send(session.historyRequest(id: id))
        let history = try session.history(replica: restarted, id: id, response: answer)
        XCTAssertEqual(history.compactMap { $0.note?.text }, ["two", "one"])

        // A task that comes round every week, ticked off on both devices
        // before they sync: one task, due at the later of the two days.
        let home = try restarted.saveTaskList(id: nil, name: "Home", now: now())
        let weekly = TaskRepeat(every: 1, unit: .week, afterDone: false)
        let bins = try restarted.saveTask(
            id: nil, typed: TypedTask(title: "Bins", notes: "", list: home, due: "2026-03-02", showsFrom: "", repeats: weekly, after: []), now: now()
        )
        try await sync(session, restarted)
        try await sync(Session(info: laptop), onLaptop)
        XCTAssertEqual(try onLaptop.taskLists(today: "2026-03-02"), [TaskList(id: home, name: "Home", openCount: 1)])
        try restarted.completeTask(id: bins, now: now(), today: "2026-03-02")
        try onLaptop.completeTask(id: bins, now: now(), today: "2026-03-10")
        try await sync(session, restarted)
        let ticked = try await sync(Session(info: laptop), onLaptop)
        XCTAssertTrue(ticked.conflicts.isEmpty)
        let task = try XCTUnwrap(onLaptop.task(id: bins))
        XCTAssertEqual(task.due, "2026-03-16")
        XCTAssertEqual(task.lastDone, "2026-03-10")
        XCTAssertEqual(task.repeatText, "Every week")
        XCTAssertEqual(try onLaptop.tasksUpcoming(today: "2026-03-10").map(\.id), [bins])
        XCTAssertEqual(onLaptop.notes().count, 1, "a task is not a note")

        // A task waits for another until that one is ticked off.
        let plain = { (title: String, after: [String]) in
            TypedTask(title: title, notes: "", list: "", due: "", showsFrom: "", repeats: nil, after: after)
        }
        let paint = try restarted.saveTask(id: nil, typed: plain("Buy paint", []), now: now())
        let wall = try restarted.saveTask(id: nil, typed: plain("Paint the wall", [paint]), now: now())
        XCTAssertEqual(restarted.task(id: wall)?.waitingFor, ["Buy paint"])
        XCTAssertEqual(restarted.task(id: paint)?.blocks, ["Paint the wall"])
        XCTAssertThrowsError(try restarted.saveTask(id: paint, typed: plain("Buy paint", [wall]), now: now()))
        try restarted.completeTask(id: paint, now: now(), today: "2026-03-10")
        XCTAssertEqual(restarted.task(id: wall)?.waitingFor, [])

        // A task that shows from a later day is kept out of what is to do
        // until then, and is with what is coming.
        let fee = try restarted.saveTask(
            id: nil, typed: TypedTask(title: "Pay the fee", notes: "", list: "", due: "", showsFrom: "2026-12-01", repeats: nil, after: []), now: now()
        )
        XCTAssertEqual(restarted.task(id: fee)?.showsFrom, "2026-12-01")
        XCTAssertFalse(try restarted.tasksIn(list: "", today: "2026-11-30").map(\.id).contains(fee))
        XCTAssertEqual(try restarted.tasksLaterIn(list: "", today: "2026-11-30").map(\.id), [fee])
        XCTAssertTrue(try restarted.tasksUpcoming(today: "2026-11-30").map(\.id).contains(fee))
        XCTAssertTrue(try restarted.tasksDue(today: "2026-12-01").map(\.id).contains(fee))
        XCTAssertTrue(restarted.tasksOpen().map(\.id).contains(fee))

        // The account lists its sign-ins, this one first; another is ended
        // from the list, this one cannot be.
        let lost = Session(info: try await signIn(server, username, password))
        let list = await send(session.devicesRequest(device: "Swift test"))
        let listed = try XCTUnwrap(try session.devices(response: list))
        XCTAssertTrue(listed.count >= 2)
        XCTAssertTrue(listed[0].current)
        XCTAssertEqual(listed[0].name, "Swift test")
        XCTAssertEqual(listed.filter(\.current).count, 1)
        let refused = await send(session.endDeviceRequest(id: listed[0].id))
        XCTAssertEqual(refused.status, 400)
        let lostList = await send(lost.devicesRequest(device: ""))
        let lostOnes = try XCTUnwrap(try lost.devices(response: lostList))
        try check(response: await send(session.endDeviceRequest(id: lostOnes[0].id)))
        let lostNow = await send(lost.accountRequest())
        XCTAssertEqual(lostNow.status, 401)
        let hereNow = await send(session.accountRequest())
        XCTAssertEqual(hereNow.status, 200)

        // Signed out, the device is told so, and keeps its notes.
        try check(response: await send(session.logoutRequest()))
        do {
            _ = try await sync(session, restarted)
            XCTFail("synced after signing out")
        } catch let MysyncError.Failed(status, _, _, _, _) {
            XCTAssertEqual(status, 401)
        }
        XCTAssertEqual(restarted.notes().count, 1)
    }

    private func signIn(_ server: String, _ username: String, _ password: String) async throws -> SessionInfo {
        let steps = SignIn(server: server, username: username, device: "Swift test")
        let params = await send(steps.paramsRequest())
        let login = await send(try steps.loginRequest(password: password, code: "", params: params))
        return try steps.session(login: login)
    }

    @discardableResult
    private func sync(_ session: Session, _ replica: Replica) async throws -> SyncOutcome {
        var outcome = try session.finishSync(replica: replica, response: await send(try session.syncRequest(replica: replica)))
        while outcome.more {
            let next = try session.finishSync(replica: replica, response: await send(try session.syncRequest(replica: replica)))
            outcome.changed += next.changed
            outcome.more = next.more
        }
        return outcome
    }
}
