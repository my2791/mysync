import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// The one thing the core leaves to each platform: carrying a request to the
// server and bringing the answer back. What to ask and what an answer means
// is the core's business.

/// A redirect is followed only to where the request was going: the same
/// scheme, host and port, and nowhere it would travel unencrypted. What
/// carries a session or a token does not follow the server's word elsewhere.
private final class SameOrigin: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _: URLSession, task: URLSessionTask, willPerformHTTPRedirection _: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) {
        guard let asked = task.originalRequest?.url, let redirected = request.url,
              credentialURL(redirected.absoluteString) != nil else {
            completionHandler(nil)
            return
        }
        let port = { (url: URL) in url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80) }
        let same = redirected.scheme?.lowercased() == asked.scheme?.lowercased()
            && redirected.host?.lowercased() == asked.host?.lowercased()
            && port(redirected) == port(asked)
        completionHandler(same ? request : nil)
    }
}

/// An address that something with a session or a token may be sent to: one
/// it reaches encrypted (https://), or this device itself. The rule is the
/// core's (`encryptedAddress`), the same in every app and on the web.
public func credentialURL(_ text: String) -> URL? {
    guard encryptedAddress(url: text), let url = URL(string: text), url.host != nil else { return nil }
    return url
}

/// Carries a request that has a session or a token in it: to such an
/// address only, and without following a redirect anywhere else.
public func credentialData(
    for request: URLRequest, with session: URLSession = .shared
) async throws -> (Data, URLResponse) {
    guard let url = request.url, credentialURL(url.absoluteString) != nil else {
        throw URLError(.appTransportSecurityRequiresSecureConnection)
    }
    return try await session.data(for: request, delegate: SameOrigin())
}

/// Sends a request the core wrote. Never throws: when the server cannot be
/// reached the answer has status 0, which the core reads as "try again later".
/// A request to an address that is not encrypted is not sent at all.
public func send(_ request: Request, with session: URLSession = .shared) async -> Response {
    // Nothing goes to an address it would reach unencrypted. The core wrote
    // the answer for that, and reads from it why nothing was sent.
    if let refused = requestRefused(url: request.url) { return refused }
    guard let url = URL(string: request.url) else { return Response(status: 0, body: "") }
    var call = URLRequest(url: url)
    call.httpMethod = request.method
    call.cachePolicy = .reloadIgnoringLocalCacheData
    if let token = request.token {
        call.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
    }
    if let body = request.body {
        call.setValue("application/json", forHTTPHeaderField: "Content-Type")
        call.httpBody = Data(body.utf8)
    }
    do {
        let (data, answer) = try await credentialData(for: call, with: session)
        let status = (answer as? HTTPURLResponse)?.statusCode ?? 0
        return Response(status: UInt16(clamping: status), body: String(decoding: data, as: UTF8.self))
    } catch {
        return Response(status: 0, body: "")
    }
}

/// Fetches every version of an item the server has. The server gives them a
/// page at a time, newest first; the core says what to ask next and joins
/// the pages into one answer, which its history readers take. Throws what
/// the core makes of a page that failed, so a history is whole or an error.
public func sendHistory(_ session: Session, id: String, with urlSession: URLSession = .shared) async throws -> Response {
    var pages: [Response] = []
    var request: Request? = session.historyRequest(id: id)
    while let next = request {
        let answer = await send(next, with: urlSession)
        pages.append(answer)
        request = try session.nextHistoryRequest(id: id, response: answer)
    }
    return try session.combineHistoryPages(responses: pages)
}

/// Milliseconds since 1970, as the core counts time.
public func now() -> Int64 {
    Int64(Date().timeIntervalSince1970 * 1000)
}
