import Foundation
import MysyncCore

/// Only a sealed chunk and a short-lived, digest-bound ticket enter the
/// system queue. A background URLSession cannot veto a cross-origin redirect.
@MainActor
final class BackgroundChunk: NSObject, URLSessionTaskDelegate {
    static let shared = BackgroundChunk()
    private var continuations: [Int: CheckedContinuation<HTTPURLResponse, Error>] = [:]
    private var unsupportedServer: String?
    private lazy var session: URLSession = {
        let configuration = URLSessionConfiguration.background(withIdentifier: Bundle.main.bundleIdentifier! + ".chunks")
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.timeoutIntervalForResource = 600
        // After process death the manifest builder is gone. The next foreground
        // launch restarts the file and the replica reclaims abandoned chunks.
        configuration.sessionSendsLaunchEvents = false
        return URLSession(configuration: configuration, delegate: self, delegateQueue: .main)
    }()

    func recover() {
        session.getAllTasks { tasks in
            Task { @MainActor in
                for task in tasks where self.continuations[task.taskIdentifier] == nil { task.cancel() }
            }
        }
        try? FileManager.default.removeItem(at: directory)
    }

    private var directory: URL {
        FileManager.default.temporaryDirectory.appendingPathComponent("sealed-imports", isDirectory: true)
    }

    /// Older servers still work through the ordinary authenticated transport.
    func upload(_ body: Data, request: URLRequest, server: String) async throws -> HTTPURLResponse? {
        guard unsupportedServer != server, let url = request.url, let target = credentialURL(server + "/v1/background-upload") else {
            return nil
        }
        var issue = request
        issue.url = url.appendingPathComponent("ticket")
        issue.httpBody = nil
        let (data, response) = try await credentialData(for: issue)
        guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
        if [404, 405].contains(http.statusCode) { unsupportedServer = server; return nil }
        if http.statusCode >= 400 { return http }
        guard http.statusCode == 200 else { throw URLError(.badServerResponse) }
        struct Grant: Decodable { let ticket: UUID }
        let grant = try JSONDecoder().decode(Grant.self, from: data)
        var upload = URLRequest(url: target)
        upload.httpMethod = "POST"
        upload.setValue("Bearer " + grant.ticket.uuidString.lowercased(), forHTTPHeaderField: "Authorization")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appendingPathComponent(UUID().uuidString)
        try body.write(to: file, options: .completeFileProtectionUntilFirstUserAuthentication)
        defer { try? FileManager.default.removeItem(at: file) }
        try Task.checkCancellation()
        let task = session.uploadTask(with: upload, fromFile: file)
        let answer: HTTPURLResponse = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                continuations[task.taskIdentifier] = continuation
                task.resume()
                if Task.isCancelled { task.cancel() }
            }
        } onCancel: { task.cancel() }
        guard answer.url == target else { throw URLError(.badServerResponse) }
        // A consumed or expired ticket needs a fresh grant for the retry.
        if answer.statusCode == 401 { throw URLError(.networkConnectionLost) }
        guard answer.statusCode == 204 || answer.statusCode >= 400 else { throw URLError(.badServerResponse) }
        return answer
    }

    nonisolated func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        Task { @MainActor in
            guard let continuation = self.continuations.removeValue(forKey: task.taskIdentifier) else { return }
            if let error { continuation.resume(throwing: error) }
            else if let response = task.response as? HTTPURLResponse { continuation.resume(returning: response) }
            else { continuation.resume(throwing: URLError(.badServerResponse)) }
        }
    }
}
