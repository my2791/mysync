import Foundation
import MysyncCore

// Bringing one copy of a repository up to date with another, from this
// device: the copy that is ahead is asked for the commits the other lacks,
// in git's own protocol, and they are handed on as they came. The core
// writes every request and reads every answer (core/src/repo_update.rs);
// here they are carried, and the commits kept in a file between the two.

/// How bringing a copy up to date ended.
struct RepoUpdateOutcome: Equatable {
    /// What was done, or why there was nothing to do, in a sentence.
    var text: String
    /// What was left alone, in a sentence; empty when nothing was.
    var note: String
    /// Something was sent.
    var changed: Bool
}

/// A provider that sends the app elsewhere is not followed there with a
/// token: only the same site, as when a repository was renamed.
private final class SameSite: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _: URLSession, task: URLSessionTask, willPerformHTTPRedirection _: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) {
        let asked = task.originalRequest?.url
        let same = request.url.flatMap { credentialURL($0.absoluteString) } != nil
            && request.url?.host == asked?.host && request.url?.scheme == asked?.scheme && request.url?.port == asked?.port
        completionHandler(same ? request : nil)
    }
}

/// Nothing of a repository is kept by the system: no cache, no cookies.
private let gitSession = URLSession(configuration: .ephemeral, delegate: SameSite(), delegateQueue: nil)

private func gitCall(_ request: GitRequest) -> URLRequest? {
    guard let url = credentialURL(request.url) else { return nil }
    var call = URLRequest(url: url)
    call.httpMethod = request.method
    call.cachePolicy = .reloadIgnoringLocalCacheData
    call.setValue(request.authorization, forHTTPHeaderField: "Authorization")
    call.setValue(request.accept, forHTTPHeaderField: "Accept")
    if let type = request.contentType { call.setValue(type, forHTTPHeaderField: "Content-Type") }
    return call
}

private func httpStatus(_ answer: URLResponse) -> UInt16 {
    UInt16(clamping: (answer as? HTTPURLResponse)?.statusCode ?? 0)
}

/// Carries a request whose answer is small. Status 0 when the provider
/// could not be reached, which the core says in words.
private func gitAsk(_ request: GitRequest) async -> (UInt16, Data) {
    guard var call = gitCall(request) else { return (0, Data()) }
    call.httpBody = request.body
    guard let (data, answer) = try? await gitSession.data(for: call) else { return (0, Data()) }
    return (httpStatus(answer), data)
}

/// A file of this app's own that is gone when the work is done.
private func gitScratch() -> URL {
    FileManager.default.temporaryDirectory.appendingPathComponent("repo-update-\(UUID().uuidString)")
}

/// Carries a request whose answer can be large, into a file.
private func gitFetch(_ request: GitRequest, into file: URL) async -> UInt16 {
    guard var call = gitCall(request) else { return 0 }
    call.httpBody = request.body
    guard let (arrived, answer) = try? await gitSession.download(for: call) else { return 0 }
    // The system removes what it downloaded; it is kept under another name.
    guard (try? FileManager.default.moveItem(at: arrived, to: file)) != nil else { return 0 }
    return httpStatus(answer)
}

/// Writes what is to be sent: `first`, then `fetched` from `start` to its
/// end, a piece at a time so that a large pack never fills the memory.
/// Says how many bytes that is.
private func gitCompose(_ first: Data, then fetched: URL, from start: UInt64, into file: URL) throws -> UInt64 {
    FileManager.default.createFile(atPath: file.path, contents: first)
    let from = try FileHandle(forReadingFrom: fetched)
    defer { try? from.close() }
    let to = try FileHandle(forWritingTo: file)
    defer { try? to.close() }
    try from.seek(toOffset: start)
    try to.seekToEnd()
    var size = UInt64(first.count)
    while let piece = try from.read(upToCount: 1 << 20), !piece.isEmpty {
        try to.write(contentsOf: piece)
        size += UInt64(piece.count)
    }
    return size
}

extension ReposModel {
    /// Brings the copy `to` up to date with the copy `from`: the default
    /// branch of `from`, moved forward only, and the tags `to` lacks.
    /// `say` is told what is going on, a step at a time. Throws the reason
    /// in words when it cannot be done, or would lose commits.
    func bringUpToDate(from: RepoCopy, to: RepoCopy, say: @escaping @MainActor (String) -> Void) async throws -> RepoUpdateOutcome {
        let names = (account(from.account)?.name ?? "the one", account(to.account)?.name ?? "the other")
        let outcome = try await ReposModel.bring(
            replica,
            from: RepoPlace(account: from.account, path: from.repo.path),
            to: RepoPlace(account: to.account, path: to.repo.path),
            branches: (from.repo.branch, to.repo.branch),
            names: names,
            say: say
        )
        // Both are asked again, so that the list shows what is true now.
        if outcome.changed { read([from.account, to.account]) }
        return outcome
    }

    private nonisolated static func bring(
        _ replica: Replica, from: RepoPlace, to: RepoPlace, branches: (String, String), names: (String, String),
        say: @escaping @MainActor (String) -> Void
    ) async throws -> RepoUpdateOutcome {
        await say("Asking \(names.0) and \(names.1) what they have…")
        let (asked, askedToTake) = (try replica.repoRefsRequest(place: from, writing: false), try replica.repoRefsRequest(place: to, writing: true))
        async let has = gitAsk(asked)
        async let had = gitAsk(askedToTake)
        let (source, target) = await (has, had)
        let plan = try replica.repoUpdatePlan(
            from: from, to: to, branch: branches.0, toBranch: branches.1,
            fromStatus: source.0, fromRefs: source.1, toStatus: target.0, toRefs: target.1
        )
        if plan.nothing { return RepoUpdateOutcome(text: plan.text, note: plan.note, changed: false) }

        if plan.check {
            await say("Making sure nothing at \(names.1) would be lost…")
            let question = try replica.repoAncestryRequest(from: from, plan: plan)
            let answer = await send(question)
            try replica.repoAncestry(from: from, to: to, plan: plan, response: answer)
        }

        await say("Fetching from \(names.0)…")
        let (fetched, sending) = (gitScratch(), gitScratch())
        defer {
            try? FileManager.default.removeItem(at: fetched)
            try? FileManager.default.removeItem(at: sending)
        }
        let wanted = try replica.repoFetchRequest(from: from, plan: plan)
        let fetchStatus = await gitFetch(wanted, into: fetched)
        let head = (try? FileHandle(forReadingFrom: fetched)).flatMap { file -> Data? in
            defer { try? file.close() }
            return try? file.read(upToCount: 4096)
        } ?? Data()
        let start = try replica.repoPackStart(from: from, status: fetchStatus, head: head)

        let push = try replica.repoPushRequest(to: to, plan: plan)
        let size = try gitCompose(push.body ?? Data(), then: fetched, from: start, into: sending)
        let amount = ByteCountFormatter.string(fromByteCount: Int64(clamping: size), countStyle: .file)
        await say("Sending \(amount) to \(names.1)…")
        var answer: (UInt16, Data) = (0, Data())
        if let sent = gitCall(push), let (data, response) = try? await gitSession.upload(for: sent, fromFile: sending) {
            answer = (httpStatus(response), data)
        }
        let text = try replica.repoPushResult(to: to, plan: plan, status: answer.0, body: answer.1)
        return RepoUpdateOutcome(text: text, note: plan.note, changed: true)
    }
}
