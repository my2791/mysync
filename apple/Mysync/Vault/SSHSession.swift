import Foundation
import NIOCore
import NIOPosix
import NIOSSH

#if canImport(CryptoKit)
import CryptoKit
#else
import Crypto
#endif

/// One shell on a server, over SSH, from this device straight to the server:
/// nothing in between, and the key never leaves the app. The SSH itself is
/// Apple's SwiftNIO SSH; this file is what the vault makes of it: sign in
/// with an entry's key, check the server's own key, open a shell with a
/// terminal, and carry what is typed and what comes back.
///
/// Nothing here draws: `SSHTerminalView.swift` is the screen.
final class SSHSession: @unchecked Sendable {
    /// Where to, and as whom.
    struct Server: Sendable {
        var host: String
        var port: Int
        var user: String
    }

    /// Why a connection was not made, or ended, in words fit to show.
    struct Problem: Error, LocalizedError, Sendable {
        var message: String
        var errorDescription: String? { message }

        static let keyChanged = Problem(message: "The server’s key is not the one this entry remembers. It may be another machine answering in its place. If the server was set up anew, empty “Server key” in the entry and connect again.")
        static let keyRefused = Problem(message: "The server’s key was not accepted.")
        static let notLetIn = Problem(message: "The server did not accept the key. Is the public key in the account’s authorized_keys there, and the username right?")
        static let noShell = Problem(message: "The server refused to open a shell.")
    }

    /// The server's own key, the first time it is seen or when the entry
    /// remembers none: as a line to remember, and as the fingerprint
    /// `ssh` shows. Answering `true` goes on.
    typealias AskAboutServerKey = @Sendable (_ line: String, _ fingerprint: String) async -> Bool

    private let server: Server
    private let key: NIOSSHPrivateKey
    private let rememberedServerKey: String
    private let askAboutServerKey: AskAboutServerKey
    /// What the server sent: bytes for the terminal. Not on the main thread.
    private let output: @Sendable ([UInt8]) -> Void
    /// The shell is over; with why, when it did not end by itself. Called once, not on the main thread.
    private let ended: @Sendable (Problem?) -> Void

    private let lock = NSLock()
    private var connection: Channel?
    private var shell: Channel?
    private var isOver = false
    private var closing = false

    init(
        server: Server,
        key: NIOSSHPrivateKey,
        rememberedServerKey: String,
        askAboutServerKey: @escaping AskAboutServerKey,
        output: @escaping @Sendable ([UInt8]) -> Void,
        ended: @escaping @Sendable (Problem?) -> Void
    ) {
        self.server = server
        self.key = key
        self.rememberedServerKey = rememberedServerKey
        self.askAboutServerKey = askAboutServerKey
        self.output = output
        self.ended = ended
    }

    /// The key SwiftNIO SSH signs with, from what the core read out of the
    /// entry's private key (`sshSigningKey`).
    static func key(algorithm: String, secret: Data) throws -> NIOSSHPrivateKey {
        switch algorithm {
        case "ed25519": return NIOSSHPrivateKey(ed25519Key: try Curve25519.Signing.PrivateKey(rawRepresentation: secret))
        case "p256": return NIOSSHPrivateKey(p256Key: try P256.Signing.PrivateKey(rawRepresentation: secret))
        case "p384": return NIOSSHPrivateKey(p384Key: try P384.Signing.PrivateKey(rawRepresentation: secret))
        default: throw Problem(message: "This kind of key cannot be used here.")
        }
    }

    /// A key's fingerprint as `ssh` and `ssh-keygen -l` show it, from its
    /// `ssh-ed25519 AAAA…` line; empty for a line that is not one.
    static func fingerprint(ofKeyLine line: String) -> String {
        let parts = line.split(separator: " ")
        guard parts.count >= 2, let blob = Data(base64Encoded: String(parts[1])) else { return "" }
        let digest = Data(SHA256.hash(data: blob)).base64EncodedString()
        return "SHA256:" + digest.trimmingCharacters(in: CharacterSet(charactersIn: "="))
    }

    /// Connects, signs in and opens a shell on a terminal of this size.
    /// Returns once the shell is open; throws why it is not. After it has
    /// returned, `ended` is called when the shell is over.
    func start(columns: Int, rows: Int) async throws {
        let serverKeys = ServerKeyCheck(remembered: rememberedServerKey, ask: askAboutServerKey)
        let signIn = SignIn(user: server.user, key: key)
        let failures = Failures()
        let bootstrap = ClientBootstrap(group: MultiThreadedEventLoopGroup.singleton)
            .channelInitializer { channel in
                channel.eventLoop.makeCompletedFuture {
                    var configuration = SSHClientConfiguration(userAuthDelegate: signIn, serverAuthDelegate: serverKeys)
                    // After the library's own AES-GCM, the older pair every server has (SSHCiphers.swift).
                    configuration.transportProtectionSchemes += [
                        SSHAES256CounterModeProtection.self, SSHAES128CounterModeProtection.self,
                    ]
                    let ssh = NIOSSHHandler(
                        role: .client(configuration),
                        allocator: channel.allocator,
                        inboundChildChannelInitializer: nil
                    )
                    try channel.pipeline.syncOperations.addHandler(ssh)
                    try channel.pipeline.syncOperations.addHandler(failures)
                }
            }
            .connectTimeout(.seconds(15))
            .channelOption(ChannelOptions.socket(SocketOptionLevel(IPPROTO_TCP), TCP_NODELAY), value: 1)
            .channelOption(ChannelOptions.socket(SocketOptionLevel(SOL_SOCKET), SO_KEEPALIVE), value: 1)

        let connection: Channel
        do {
            connection = try await bootstrap.connect(host: server.host, port: server.port).get()
        } catch {
            throw Problem(message: "\(server.host) could not be reached on port \(server.port): \(Self.words(error))")
        }
        let adopted: Bool = lock.withLock {
            if closing { return false }
            self.connection = connection
            return true
        }
        guard adopted else {
            connection.close(promise: nil)
            throw Problem(message: "Closed.")
        }

        let terminal = ShellChannel(columns: columns, rows: rows, output: output) { [weak self] problem in
            self?.over(problem)
        }
        do {
            let shell = try await connection.eventLoop.flatSubmit { () -> EventLoopFuture<Channel> in
                let opened = connection.eventLoop.makePromise(of: Channel.self)
                do {
                    let ssh = try connection.pipeline.syncOperations.handler(type: NIOSSHHandler.self)
                    ssh.createChannel(opened, channelType: .session) { channel, _ in
                        channel.eventLoop.makeCompletedFuture {
                            try channel.pipeline.syncOperations.addHandler(terminal)
                        }
                    }
                } catch {
                    opened.fail(error)
                }
                return opened.futureResult
            }.get()
            try await terminal.opened(on: shell.eventLoop).get()
            lock.withLock { self.shell = shell }
        } catch {
            connection.close(promise: nil)
            // What stopped it is rarely what the channel says ("closed"):
            // the two who were asked along the way know better.
            if let problem = serverKeys.problem ?? signIn.problem ?? (error as? Problem) { throw problem }
            throw Problem(message: "The connection failed: \(Self.words(failures.first ?? error))")
        }
        // The line going down ends the shell too, when the shell did not say so first.
        connection.closeFuture.whenComplete { [weak self] _ in self?.over(nil) }
    }

    /// What was typed, on its way to the server.
    func send(_ bytes: [UInt8]) {
        guard let shell = lock.withLock({ self.shell }) else { return }
        var buffer = shell.allocator.buffer(capacity: bytes.count)
        buffer.writeBytes(bytes)
        shell.writeAndFlush(buffer, promise: nil)
    }

    /// The terminal changed size: the server's programs are told.
    func resize(columns: Int, rows: Int) {
        guard let shell = lock.withLock({ self.shell }), columns > 0, rows > 0 else { return }
        let change = SSHChannelRequestEvent.WindowChangeRequest(
            terminalCharacterWidth: columns, terminalRowHeight: rows, terminalPixelWidth: 0, terminalPixelHeight: 0
        )
        shell.triggerUserOutboundEvent(change, promise: nil)
    }

    /// Hangs up. Safe at any time, more than once.
    func close() {
        let connection: Channel? = lock.withLock {
            closing = true
            return self.connection
        }
        connection?.close(promise: nil)
    }

    private func over(_ problem: Problem?) {
        // Hung up from here: however the line then breaks is no news.
        let (first, wanted): (Bool, Bool) = lock.withLock {
            if isOver { return (false, closing) }
            isOver = true
            return (true, closing)
        }
        guard first else { return }
        close()
        ended(wanted ? nil : problem)
    }

    /// An error of the network or of SSH, as short as it can be said.
    static func words(_ error: Error) -> String {
        if let problem = error as? Problem { return problem.message }
        if let error = error as? NIOConnectionError {
            if let failure = error.connectionErrors.last { return words(failure.error) }
            if error.dnsAError != nil || error.dnsAAAAError != nil { return "no server goes by that name" }
            return "no answer"
        }
        if error is ChannelError, case ChannelError.connectTimeout = error { return "no answer in 15 seconds" }
        let said = String(describing: error)
        if said.contains("tcpShutdown") { return "the line went down" }
        if said.contains("keyExchangeNegotiationFailure") {
            return "the server and this app have no way of encrypting in common, or the server has only an RSA key of its own"
        }
        if case ChannelError.eof = error { return "the server hung up" }
        if case ChannelError.ioOnClosedChannel = error { return "the server hung up" }
        if case ChannelError.alreadyClosed = error { return "the server hung up" }
        if let error = error as? IOError { return String(cString: strerror(error.errnoCode)).lowercased() }
        return String(describing: error)
    }
}

/// The server proves who it is with a key of its own. One the entry
/// remembers must be the same again; a new one is the user's to accept.
private final class ServerKeyCheck: NIOSSHClientServerAuthenticationDelegate, @unchecked Sendable {
    private let remembered: String
    private let ask: SSHSession.AskAboutServerKey
    private let lock = NSLock()
    private var found: SSHSession.Problem?

    var problem: SSHSession.Problem? { lock.withLock { found } }

    init(remembered: String, ask: @escaping SSHSession.AskAboutServerKey) {
        self.remembered = remembered.trimmingCharacters(in: .whitespacesAndNewlines)
        self.ask = ask
    }

    func validateHostKey(hostKey: NIOSSHPublicKey, validationCompletePromise: EventLoopPromise<Void>) {
        let line = String(openSSHPublicKey: hostKey)
        if !remembered.isEmpty {
            // Compared as keys, so that a comment or a host name around the remembered line does no harm.
            let known = remembered.split(separator: " ").drop { !$0.hasPrefix("ssh-") && !$0.hasPrefix("ecdsa-") }
            let same = (try? NIOSSHPublicKey(openSSHPublicKey: known.joined(separator: " "))) == hostKey
            if same {
                validationCompletePromise.succeed(())
            } else {
                refuse(.keyChanged, validationCompletePromise)
            }
            return
        }
        let (ask, fingerprint) = (self.ask, SSHSession.fingerprint(ofKeyLine: line))
        Task {
            if await ask(line, fingerprint) {
                validationCompletePromise.succeed(())
            } else {
                self.refuse(.keyRefused, validationCompletePromise)
            }
        }
    }

    private func refuse(_ problem: SSHSession.Problem, _ promise: EventLoopPromise<Void>) {
        lock.withLock { found = problem }
        promise.fail(problem)
    }
}

/// Signing in: with the entry's key, once. There is nothing else to try.
private final class SignIn: NIOSSHClientUserAuthenticationDelegate, @unchecked Sendable {
    private let user: String
    private let key: NIOSSHPrivateKey
    private let lock = NSLock()
    private var offered = false
    private var found: SSHSession.Problem?

    var problem: SSHSession.Problem? { lock.withLock { found } }

    init(user: String, key: NIOSSHPrivateKey) {
        self.user = user
        self.key = key
    }

    func nextAuthenticationType(
        availableMethods: NIOSSHAvailableUserAuthenticationMethods,
        nextChallengePromise: EventLoopPromise<NIOSSHUserAuthenticationOffer?>
    ) {
        let first: Bool = lock.withLock {
            if offered || !availableMethods.contains(.publicKey) {
                found = .notLetIn
                return false
            }
            offered = true
            return true
        }
        // Failing, not answering "nothing": that would leave the line open, waiting.
        guard first else { return nextChallengePromise.fail(SSHSession.Problem.notLetIn) }
        nextChallengePromise.succeed(
            NIOSSHUserAuthenticationOffer(username: user, serviceName: "", offer: .privateKey(.init(privateKey: key)))
        )
    }
}

/// An error on the connection closes it. The first one is kept: it says
/// why, where all that who waits hears is that the line is closed.
private final class Failures: ChannelInboundHandler, @unchecked Sendable {
    typealias InboundIn = Any

    private let lock = NSLock()
    private var error: Error?

    var first: Error? { lock.withLock { error } }

    func errorCaught(context: ChannelHandlerContext, error: Error) {
        lock.withLock { if self.error == nil { self.error = error } }
        context.close(promise: nil)
    }
}

/// The shell's end of the line: asks the server for a terminal and a shell,
/// then passes bytes both ways.
///
/// Sendable only so that it can be handed to its channel: everything in it
/// happens on that channel's own thread.
private final class ShellChannel: ChannelDuplexHandler, @unchecked Sendable {
    typealias InboundIn = SSHChannelData
    typealias OutboundIn = ByteBuffer
    typealias OutboundOut = SSHChannelData

    private let columns: Int
    private let rows: Int
    private let output: @Sendable ([UInt8]) -> Void
    private let over: @Sendable (SSHSession.Problem?) -> Void
    /// The answers still owed: one for the terminal, one for the shell.
    private var awaited = 2
    private var ready: EventLoopPromise<Void>?
    private var readyResult: Result<Void, Error>?
    private var problem: SSHSession.Problem?

    init(
        columns: Int,
        rows: Int,
        output: @escaping @Sendable ([UInt8]) -> Void,
        over: @escaping @Sendable (SSHSession.Problem?) -> Void
    ) {
        self.columns = columns
        self.rows = rows
        self.output = output
        self.over = over
    }

    /// Done when the server has granted the shell; fails when it has not.
    func opened(on loop: EventLoop) -> EventLoopFuture<Void> {
        loop.flatSubmit {
            if let result = self.readyResult { return loop.makeCompletedFuture(result) }
            let promise = loop.makePromise(of: Void.self)
            self.ready = promise
            return promise.futureResult
        }
    }

    private func settle(_ result: Result<Void, Error>) {
        guard readyResult == nil else { return }
        readyResult = result
        ready?.completeWith(result)
        ready = nil
    }

    func handlerAdded(context: ChannelHandlerContext) {
        _ = context.channel.setOption(ChannelOptions.allowRemoteHalfClosure, value: true)
    }

    func channelActive(context: ChannelHandlerContext) {
        let terminal = SSHChannelRequestEvent.PseudoTerminalRequest(
            wantReply: true,
            term: "xterm-256color",
            terminalCharacterWidth: max(columns, 1),
            terminalRowHeight: max(rows, 1),
            terminalPixelWidth: 0,
            terminalPixelHeight: 0,
            terminalModes: SSHTerminalModes([:])
        )
        context.triggerUserOutboundEvent(terminal, promise: nil)
        context.triggerUserOutboundEvent(SSHChannelRequestEvent.ShellRequest(wantReply: true), promise: nil)
        context.fireChannelActive()
    }

    func userInboundEventTriggered(context: ChannelHandlerContext, event: Any) {
        switch event {
        case is ChannelSuccessEvent:
            awaited -= 1
            if awaited == 0 { settle(.success(())) }
        case is ChannelFailureEvent:
            problem = .noShell
            settle(.failure(SSHSession.Problem.noShell))
            context.close(promise: nil)
        default:
            context.fireUserInboundEventTriggered(event)
        }
    }

    func channelRead(context: ChannelHandlerContext, data: NIOAny) {
        // What a program writes as errors belongs on the terminal too.
        guard case .byteBuffer(let buffer) = unwrapInboundIn(data).data else { return }
        output(Array(buffer.readableBytesView))
    }

    func write(context: ChannelHandlerContext, data: NIOAny, promise: EventLoopPromise<Void>?) {
        let bytes = unwrapOutboundIn(data)
        context.write(wrapOutboundOut(SSHChannelData(type: .channel, data: .byteBuffer(bytes))), promise: promise)
    }

    func errorCaught(context: ChannelHandlerContext, error: Error) {
        if problem == nil { problem = SSHSession.Problem(message: "The connection broke: \(SSHSession.words(error))") }
        context.close(promise: nil)
    }

    func channelInactive(context: ChannelHandlerContext) {
        settle(.failure(problem ?? SSHSession.Problem.noShell))
        over(problem)
        context.fireChannelInactive()
    }
}
