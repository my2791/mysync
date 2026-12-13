import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// The one thing the core leaves to each platform: carrying a request to the
// server and bringing the answer back. What to ask and what an answer means
// is the core's business.

/// Credential-bearing traffic follows redirects only within its original
/// approved origin. A debug build also permits literal loopback HTTP so that
/// a local development server needs no certificate.
private final class CredentialRedirects: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _: URLSession, task: URLSessionTask, willPerformHTTPRedirection _: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) {
        guard let asked = task.originalRequest?.url, let redirected = request.url,
              credentialURL(asked.absoluteString) != nil,
              credentialURL(redirected.absoluteString) != nil else {
            completionHandler(nil)
            return
        }
        let port = { (url: URL) in url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80) }
        let same = redirected.scheme?.caseInsensitiveCompare(asked.scheme ?? "") == .orderedSame
            && redirected.host?.caseInsensitiveCompare(asked.host ?? "") == .orderedSame
            && port(redirected) == port(asked)
        completionHandler(same ? request : nil)
    }
}

private func isLoopback(_ host: String) -> Bool {
    let host = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
    if host.caseInsensitiveCompare("localhost") == .orderedSame || host == "::1" { return true }
    let parts = host.split(separator: ".", omittingEmptySubsequences: false)
    return parts.count == 4 && parts.first == "127" && parts.allSatisfy { UInt8($0) != nil }
}

/// A URL to which account or provider credentials may be sent. Release
/// builds require HTTPS; debug builds additionally allow literal loopback.
public func credentialURL(_ text: String) -> URL? {
    guard let url = URL(string: text), let host = url.host else { return nil }
    if url.scheme?.lowercased() == "https" { return url }
    #if DEBUG
    if url.scheme?.lowercased() == "http", isLoopback(host) { return url }
    #endif
    return nil
}

/// Carries a request with credential-safe URL and redirect checks.
public func credentialData(
    for request: URLRequest, with session: URLSession = .shared
) async throws -> (Data, URLResponse) {
    guard let url = request.url, credentialURL(url.absoluteString) != nil else {
        throw URLError(.unsupportedURL)
    }
    return try await session.data(for: request, delegate: CredentialRedirects())
}

/// Sends a request the core wrote. Never throws: when the server cannot be
/// reached the answer has status 0, which the core reads as "try again later".
public func send(_ request: Request, with session: URLSession = .shared) async -> Response {
    guard let url = credentialURL(request.url) else { return Response(status: 0, body: "") }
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

/// Milliseconds since 1970, as the core counts time.
public func now() -> Int64 {
    Int64(Date().timeIntervalSince1970 * 1000)
}
