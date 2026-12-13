import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// The one thing the core leaves to each platform: carrying a request to the
// server and bringing the answer back. What to ask and what an answer means
// is the core's business.

/// Sends a request the core wrote. Never throws: when the server cannot be
/// reached the answer has status 0, which the core reads as "try again later".
public func send(_ request: Request, with session: URLSession = .shared) async -> Response {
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
        let (data, answer) = try await session.data(for: call)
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
