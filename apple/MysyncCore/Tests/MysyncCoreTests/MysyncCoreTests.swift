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

    func testNothingIsSentToAnAddressThatIsNotEncrypted() async {
        XCTAssertNotNil(credentialURL("https://sync.example.org"))
        XCTAssertNil(credentialURL("http://192.168.1.5:3000"))
        XCTAssertNil(credentialURL("http://sync.local"))
        XCTAssertNil(credentialURL("http://127.0.0.1.example.org"))
        // This device itself is no network to cross: the same in every build.
        XCTAssertNotNil(credentialURL("http://127.0.0.1:3000"))
        XCTAssertNotNil(credentialURL("http://[::1]:3000"))
        XCTAssertNotNil(credentialURL("http://localhost:3000"))

        // The request is answered without being sent, and the answer says why:
        // not that the server cannot be reached.
        let answer = await send(registrationRequest(server: "http://192.168.1.5:3000"))
        XCTAssertEqual(answer.status, 0)
        XCTAssertFalse(registrationOpen(response: answer))
        XCTAssertThrowsError(try check(response: answer)) { error in
            guard case let MysyncError.Failed(_, message, unreachable, _, _) = error else { return XCTFail("\(error)") }
            XCTAssertFalse(unreachable)
            XCTAssertTrue(message.contains("not encrypted"), message)
        }
        XCTAssertThrowsError(try registerRequest(server: "http://sync.local", username: "ada", password: "correct horse battery"))
    }

    /// Which models there are is asked of the provider, and an answer that is no list changes nothing.
    func testTheModelsAreRefreshed() throws {
        let replica = try Replica(masterKey: Data(repeating: 7, count: 32).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: ""), records: [])
        XCTAssertTrue(replica.recipeModelRequests().isEmpty)
        try replica.setRecipeKey(key: "sk-ant-test-1234", now: 1)
        try replica.setRecipeModel(model: "claude-opus-5-5", now: 1)
        let request = try XCTUnwrap(replica.recipeModelRequests().first)
        XCTAssertTrue(request.url.hasPrefix("https://api.anthropic.com/v1/models"))
        XCTAssertEqual(request.headers.first { $0.name == "x-api-key" }?.value, "sk-ant-test-1234")

        let before = replica.recipeModels()
        XCTAssertFalse(replica.takeRecipeModels(request: request, response: Response(status: 0, body: ""), now: 2))
        XCTAssertEqual(replica.recipeModels(), before)

        let yes = ["supported": true]
        let can: [String: Any] = ["image_input": yes, "structured_outputs": yes, "effort": ["medium": yes], "thinking": ["types": ["adaptive": yes]]]
        let next: [String: Any] = ["id": "claude-next", "display_name": "Claude Next", "capabilities": can]
        let list: [String: Any] = ["data": [next], "has_more": false]
        let answer = Response(status: 200, body: String(decoding: try JSONSerialization.data(withJSONObject: list), as: UTF8.self))
        XCTAssertTrue(replica.takeRecipeModels(request: request, response: answer, now: 3))
        XCTAssertEqual(replica.recipeModels().first?.name, "Claude Next")
        XCTAssertFalse(replica.recipeSettings().modelAvailable)
        XCTAssertEqual(replica.recipeModelName(id: "claude-opus-5-5"), "Claude Opus 5.5")
        try replica.setRecipeModel(model: "claude-next", now: 4)
        XCTAssertTrue(replica.recipeSettings().modelAvailable)

        // An answer that comes after that to a later question changes nothing.
        let first = try XCTUnwrap(replica.recipeModelRequests().first)
        let second = try XCTUnwrap(replica.recipeModelRequests().first)
        XCTAssertFalse(replica.takeRecipeModels(request: second, response: answer, now: 5))
        let older = Response(status: 200, body: answer.body.replacingOccurrences(of: "claude-next", with: "claude-before"))
        XCTAssertFalse(replica.takeRecipeModels(request: first, response: older, now: 6))
        XCTAssertTrue(replica.recipeSettings().modelAvailable)
    }

    /// A recipe is read by Claude: the core writes what is asked and reads
    /// what comes back, and an app only carries it. Here the answer is made up.
    func testARecipeIsReadAndKept() throws {
        let replica = try Replica(masterKey: Data(repeating: 7, count: 32).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: ""), records: [])
        // Without a key nothing can be asked.
        XCTAssertThrowsError(try replica.scanRecipeRequest(source: .text, text: "Lentil soup", pictures: []))
        try replica.setRecipeKey(key: "sk-ant-test-1234", now: 1)
        try replica.setRecipeLanguage(language: "English", now: 1)
        let settings = replica.recipeSettings()
        XCTAssertTrue(settings.hasKey)
        XCTAssertEqual(settings.keyEnding, "1234")
        XCTAssertTrue(settings.modelAvailable)
        XCTAssertTrue(replica.recipeModels().contains { $0.id == settings.model })

        let request = try replica.scanRecipeRequest(
            source: .paper, text: "My aunt’s handwriting", pictures: [RecipePicture(mime: "image/jpeg", bytes: Data([0xFF, 0xD8, 0xFF, 0xE0]))]
        )
        XCTAssertEqual(request.url, "https://api.anthropic.com/v1/messages")
        XCTAssertEqual(request.headers.first { $0.name == "x-api-key" }?.value, "sk-ant-test-1234")
        // Only a web page says that it is one.
        XCTAssertNil(request.headers.first { $0.name == "anthropic-dangerous-direct-browser-access" })
        XCTAssertFalse(request.body.contains("sk-ant-test-1234"))

        let written: [String: Any] = [
            "found": true, "problem": "", "title": "Lentil soup", "source": "", "servings": 4, "prep_minutes": 10, "cook_minutes": 25,
            "ingredients": [["group": "", "amount": "250", "unit": "g", "name": "red lentils", "note": "rinsed"]],
            "steps": ["Rinse the lentils.", "Simmer everything."], "notes": "", "tags": ["soup"],
            "nutrition": ["kcal": 310, "protein_g": 18, "carbs_g": 42, "fat_g": 6], "unclear": ["How much salt"],
        ]
        let text = String(decoding: try JSONSerialization.data(withJSONObject: written), as: UTF8.self)
        let answer: [String: Any] = ["model": settings.model, "stop_reason": "end_turn", "content": [["type": "text", "text": text]]]
        let response = Response(status: 200, body: String(decoding: try JSONSerialization.data(withJSONObject: answer), as: UTF8.self))
        guard case let .done(scanned) = try readRecipeScan(request: request, response: response) else { return XCTFail("not read") }
        XCTAssertEqual(scanned.typed.title, "Lentil soup")
        XCTAssertEqual(scanned.unclear, ["How much salt"])
        XCTAssertEqual(scanned.typed.nutrition?.estimated, true)

        var typed = scanned.typed
        typed.origin = .paper
        let id = try replica.saveRecipe(id: nil, typed: typed, now: 2)
        let recipe = try XCTUnwrap(replica.recipe(id: id))
        XCTAssertEqual(recipe.origin, .paper)
        XCTAssertEqual(recipe.totalMinutes, 35)
        // For six what was written for four.
        XCTAssertEqual(try replica.recipeIngredients(id: id, servings: 6).first?.amount, "375")
        XCTAssertEqual(try replica.listRecipes(listing: RecipeListing(tag: "soup", text: "lentil", queryJson: nil, sort: .title, descending: false)).map(\.id), [id])
        XCTAssertFalse(replica.exportRecipesJson().contains("sk-ant-test-1234"))

        // An answer that is none says why, in words.
        XCTAssertThrowsError(try readRecipeScan(request: request, response: Response(status: 401, body: ""))) { error in
            guard case let MysyncError.Failed(_, message, _, _, _) = error else { return XCTFail("\(error)") }
            XCTAssertTrue(message.contains("API key"), message)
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
        let answer = try await sendHistory(session, id: id)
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

    /// A sync that only fetches takes in what another device did and sends
    /// nothing: what waits here stays unsent, and is no reason to sync again.
    func testAFetchTakesInWhatIsNewAndSendsNothing() async throws {
        guard let server = ProcessInfo.processInfo.environment["MYSYNC_TEST_SERVER"] else {
            throw XCTSkip("MYSYNC_TEST_SERVER is not set")
        }
        let username = "swift\(UInt32.random(in: 0 ..< .max))"
        let password = "correct horse battery staple"
        let registered = await send(try registerRequest(server: server, username: username, password: password))
        try check(response: registered)
        let phone = try await signIn(server, username, password)
        let laptop = try await signIn(server, username, password)
        let onPhone = try Replica(masterKey: phone.masterKey, records: [])
        let onLaptop = try Replica(masterKey: laptop.masterKey, records: [])
        let theirs = try onPhone.createNote(title: "From the phone", text: "", tags: [], now: now())
        try await sync(Session(info: phone), onPhone)

        let mine = try onLaptop.createNote(title: "Waiting", text: "", tags: [], now: now())
        let session = Session(info: laptop)
        let answer = await send(try session.fetchRequest(replica: onLaptop))
        let outcome = try session.finishSync(replica: onLaptop, response: answer)
        XCTAssertFalse(outcome.more)
        XCTAssertEqual(outcome.pushed, 0)
        XCTAssertEqual(Set(onLaptop.notes().map(\.id)), Set([theirs, mine]))
        XCTAssertEqual(onLaptop.unsent(), 1)
        // The phone was not sent it.
        try await sync(Session(info: phone), onPhone)
        XCTAssertEqual(onPhone.notes().map(\.id), [theirs])
        // A sync of the usual kind sends it.
        try await sync(session, onLaptop)
        XCTAssertEqual(onLaptop.unsent(), 0)
        try await sync(Session(info: phone), onPhone)
        XCTAssertEqual(onPhone.notes().count, 2)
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

extension MysyncCoreTests {
    @MainActor
    func testBoundedImportAndProgress() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: root) }
        for i in 0..<9 { try Data(repeating: 1, count: 100).write(to: root.appendingPathComponent(String(i))) }
        var active = 0, peak = 0
        var seen = Set<String>()
        var previous = 0.0
        var final: FolderImport.Progress?
        await FolderImport.run(root: root, parent: "", lookup: { _, _ in .missing },
                               createFolder: { _, _ in "root" }, upload: { url, _, ahead, report in
            active += 1
            defer { active -= 1 }
            peak = max(peak, active)
            let name = url.lastPathComponent
            XCTAssertTrue(seen.insert(name).inserted)
            let id = try XCTUnwrap(Int(name))
            XCTAssertEqual(ahead?.lastPathComponent, id < 6 ? String(id + 3) : nil)
            report(0.5)
            try await Task.sleep(nanoseconds: id == 0 ? 220_000_000 : 20_000_000)
            report(1)
        }, describe: { $0.localizedDescription }, update: { state in
            XCTAssertGreaterThanOrEqual(state.fraction, previous)
            XCTAssertLessThanOrEqual(state.fraction, 1)
            previous = state.fraction
            final = state
        })
        XCTAssertEqual(peak, 3)
        XCTAssertEqual(active, 0)
        XCTAssertEqual(final?.files, 9)
        XCTAssertEqual(final?.bytesDone, 900)
        XCTAssertEqual(final?.fraction, 1)
        XCTAssertEqual(final?.activeCount, 0)
    }

    @MainActor
    func testCancelStopsAllImportWorkers() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: root) }
        for i in 0..<8 { try Data().write(to: root.appendingPathComponent(String(i))) }
        var started = 0, ended = 0
        var final: FolderImport.Progress?
        var task: Task<Void, Never>?
        task = Task {
            await FolderImport.run(root: root, parent: "", lookup: { _, _ in .missing },
                                   createFolder: { _, _ in "root" }, upload: { _, _, _, _ in
                started += 1
                defer { ended += 1 }
                if started == 3 { task?.cancel() }
                try await Task.sleep(nanoseconds: 2_000_000_000)
            }, describe: { $0.localizedDescription }, update: { final = $0 })
        }
        await task?.value
        XCTAssertEqual(started, 3)
        XCTAssertEqual(ended, 3)
        XCTAssertEqual(final?.files, 0)
        XCTAssertEqual(final?.failed.count, 0)
        XCTAssertEqual(final?.activeCount, 0)
    }

    @MainActor
    func testPausedFolderImportRebuildsOnlyMissingFiles() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: root) }
        for name in ["a", "b", "c"] { try Data().write(to: root.appendingPathComponent(name)) }
        var copied: [String] = []
        var final: FolderImport.Progress?
        func run(pause: Bool) async {
            await FolderImport.run(root: root, parent: "", parallelism: 1, lookup: { parent, name in
                if parent.isEmpty { return .folder("root") }
                return copied.contains(name) ? .conflict : .missing
            }, createFolder: { _, _ in
                XCTFail("The destination exists")
                return ""
            }, upload: { url, _, _, _ in
                if pause && !copied.isEmpty {
                    withUnsafeCurrentTask { $0?.cancel() }
                    try Task.checkCancellation()
                }
                copied.append(url.lastPathComponent)
            }, describe: { $0.localizedDescription }, update: { final = $0 })
        }
        let first = Task { await run(pause: true) }
        await first.value
        XCTAssertEqual(copied, ["a"])
        XCTAssertEqual(final?.total, 3)
        XCTAssertEqual(final?.processed, 1)
        XCTAssertEqual(final?.failed.count, 0)
        await run(pause: false)
        XCTAssertEqual(copied, ["a", "b", "c"])
        XCTAssertEqual(final?.total, 2)
        XCTAssertEqual(final?.processed, 2)
        XCTAssertEqual(final?.skipped.count, 1)
        XCTAssertEqual(final?.current, "")
    }

    func testRestartAfterSharedUploadCommit() throws {
        let key = String(repeating: "A", count: 43) // 32 zero bytes, unpadded base64url
        let replica = try Replica(masterKey: key, records: [])
        var records: [String: String] = [:]
        func checkpoint() throws -> Replica {
            for op in try replica.drainPersist() { records[op.key] = op.value }
            return try Replica(masterKey: key, records: records.map { StoredRecord(key: $0.key, value: $0.value) })
        }
        let ids = try (0..<3).map { i in
            let id = try replica.beginUpload()
            try replica.uploadSends(upload: id, chunk: String(repeating: String(i), count: 64))
            return id
        }
        XCTAssertTrue(replica.fileRemovals().isEmpty)
        XCTAssertEqual(Set(try checkpoint().fileRemovals()), Set(ids))
        replica.endUpload(upload: ids[1], kept: true)
        XCTAssertEqual(Set(try checkpoint().fileRemovals()), Set([ids[0], ids[2]]))
    }

    @MainActor
    func testRetryFolderImport() async throws {
        guard let server = ProcessInfo.processInfo.environment["MYSYNC_TEST_SERVER"] else {
            throw XCTSkip("MYSYNC_TEST_SERVER is not set")
        }
        let width = await FolderImport.parallelism(server: server)
        XCTAssertEqual(width, 3)
        let username = "files\(UInt32.random(in: 0 ..< .max))"
        let password = "correct horse battery staple"
        try check(response: await send(try registerRequest(server: server, username: username, password: password)))
        let account = try await signIn(server, username, password)
        func object(_ hash: String, body: Data? = nil) async throws -> Data {
            let url = try XCTUnwrap(URL(string: server + "/v1/objects/" + hash))
            var request = URLRequest(url: url)
            request.httpMethod = body == nil ? "GET" : "POST"
            request.httpBody = body
            request.setValue("Bearer " + account.token, forHTTPHeaderField: "Authorization")
            let (bytes, response) = try await URLSession.shared.data(for: request)
            let http = try XCTUnwrap(response as? HTTPURLResponse)
            guard (200..<300).contains(http.statusCode) else { throw URLError(.badServerResponse) }
            return bytes
        }

        let manager = FileManager.default
        let temp = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? manager.removeItem(at: temp) }
        let root = temp.appendingPathComponent("Archive")
        try manager.createDirectory(at: root.appendingPathComponent("Nested/Empty"), withIntermediateDirectories: true)
        let originals = ["same.txt": Data("hello".utf8), "Nested/same.txt": Data(repeating: 7, count: 4194305)]
        for (path, bytes) in originals { try bytes.write(to: root.appendingPathComponent(path)) }
        try manager.createSymbolicLink(at: root.appendingPathComponent("link"), withDestinationURL: temp)

        var folders = Set<String>()
        var manifests = [String: String]()
        var interrupted = false
        var progress: FolderImport.Progress?
        func attempt() async {
            await FolderImport.run(root: root, parent: "here", parallelism: width, lookup: { parent, name in
                let path = parent + "/" + name
                if folders.contains(path) { return .folder(path) }
                return manifests[path] == nil ? .missing : .conflict
            }, createFolder: { parent, name in
                let path = parent + "/" + name
                XCTAssertTrue(folders.insert(path).inserted)
                return path
            }, upload: { url, parent, _, _ in
                let path = parent + "/" + url.lastPathComponent
                XCTAssertNil(manifests[path])
                var sent = 0
                manifests[path] = try await uploadEncryptedFile(url, mime: "text/plain") { hash, sealed in
                    if sent == 1 && !interrupted {
                        interrupted = true
                        throw URLError(.networkConnectionLost)
                    }
                    _ = try await object(hash, body: sealed)
                    sent += 1
                }
            }, describe: { $0.localizedDescription }, update: { progress = $0 })
        }

        await attempt()
        XCTAssertEqual(progress?.failed.count, 1)
        XCTAssertEqual(progress?.totalBytes, 4194310)
        XCTAssertEqual(progress?.processed, 2)
        XCTAssertEqual(progress?.files, 1)
        XCTAssertEqual(manifests.count, 1)
        XCTAssertTrue(interrupted)
        await attempt()
        XCTAssertEqual(progress?.failed.count, 0)
        XCTAssertEqual(progress?.files, 1)
        XCTAssertEqual(progress?.totalBytes, 4194305)
        XCTAssertEqual(progress?.skipped.count, 2)
        XCTAssertEqual(folders, ["here/Archive", "here/Archive/Nested", "here/Archive/Nested/Empty"])
        XCTAssertEqual(manifests.count, 2)
        for (path, bytes) in originals {
            XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent(path)), bytes)
            let manifest = try XCTUnwrap(manifests["here/Archive/" + path])
            let fields = try JSONSerialization.jsonObject(with: Data(manifest.utf8)) as? [String: Any]
            let chunks = try XCTUnwrap(fields?["chunks"] as? [String])
            let reader = try FileDownload(manifest: manifest)
            var downloaded = Data()
            for (index, hash) in chunks.enumerated() {
                let sealed = try await object(hash)
                downloaded.append(try reader.read(index: UInt32(index), bytes: sealed))
            }
            XCTAssertEqual(downloaded, bytes)
        }
    }
}
