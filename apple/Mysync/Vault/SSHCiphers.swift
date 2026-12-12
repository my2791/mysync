import Foundation
import NIOCore
import NIOSSH

#if canImport(CommonCrypto)
import CommonCrypto
import CryptoKit
#else
import Crypto
import CryptoExtras
#endif

/// One more way of encrypting the line than SwiftNIO SSH brings: AES in
/// counter mode with an HMAC-SHA-256 over every packet (`aes256-ctr` or
/// `aes128-ctr` with `hmac-sha2-256`).
///
/// SwiftNIO SSH itself speaks AES-GCM only. OpenSSH has that; dropbear,
/// the small SSH server of routers, embedded systems and myos, as a rule has
/// not, and a connection to one ended before it began. Every SSH server has
/// this older pair. It is offered after AES-GCM, so a server that has both
/// is spoken to as before.
///
/// Nothing here is a cipher of our own: the AES is the system's
/// (CommonCrypto), the HMAC CryptoKit's. This file is how SSH puts a packet
/// together with them (RFC 4253, section 6, and RFC 4344).
class SSHCounterModeProtection: NIOSSHTransportProtection {
    class var cipherName: String { fatalError("the subclass says") }
    class var keyBytes: Int { fatalError("the subclass says") }

    static var macName: String? { "hmac-sha2-256" }
    static var cipherBlockSize: Int { 16 }
    static var keySizes: ExpectedKeySizes { .init(ivSize: 16, encryptionKeySize: keyBytes, macKeySize: 32) }

    var macBytes: Int { 32 }
    /// The length of a packet is encrypted with the rest of it.
    var lengthEncrypted: Bool { true }

    private var inbound: Direction
    private var outbound: Direction

    required init(initialKeys: NIOSSHSessionKeys) throws {
        (inbound, outbound) = try Self.directions(initialKeys)
    }

    func updateKeys(_ newKeys: NIOSSHSessionKeys) throws {
        (inbound, outbound) = try Self.directions(newKeys)
    }

    /// Whether the system's AES in counter mode gives what the standard says
    /// it must (NIST SP 800-38A, F.5.5, two blocks): tried once, before it
    /// is relied on.
    private static let sound: Bool = {
        func bytes(_ hex: String) -> [UInt8] {
            stride(from: 0, to: hex.count, by: 2).map { at in
                UInt8(hex.dropFirst(at).prefix(2), radix: 16) ?? 0
            }
        }
        let key = SymmetricKey(data: bytes("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4"))
        var text = bytes("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51")
        let expected = bytes("601ec313775789a5b7a7f504bbf3d228f443e3ca4d62b59aca84e990cacaf5c5")
        guard let stream = try? CounterMode(key: key, counter: bytes("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff")) else { return false }
        // In two goes, as packets come: the second must go on where the first ended.
        let done: Bool = text.withUnsafeMutableBytes { all in
            (try? stream.apply(UnsafeMutableRawBufferPointer(rebasing: all[..<16]))) != nil
                && (try? stream.apply(UnsafeMutableRawBufferPointer(rebasing: all[16...]))) != nil
        }
        return done && text == expected
    }()

    private static func directions(_ keys: NIOSSHSessionKeys) throws -> (Direction, Direction) {
        guard sound else { throw Broken.system }
        guard keys.inboundEncryptionKey.bitCount == keyBytes * 8, keys.outboundEncryptionKey.bitCount == keyBytes * 8,
              keys.initialInboundIV.count == 16, keys.initialOutboundIV.count == 16,
              keys.inboundMACKey.bitCount == 256, keys.outboundMACKey.bitCount == 256
        else { throw Broken.keys }
        return (
            Direction(stream: try CounterMode(key: keys.inboundEncryptionKey, counter: keys.initialInboundIV), macKey: keys.inboundMACKey),
            Direction(stream: try CounterMode(key: keys.outboundEncryptionKey, counter: keys.initialOutboundIV), macKey: keys.outboundMACKey)
        )
    }

    /// The first block of a packet holds its length: it is decrypted where
    /// it lies, so that the length can be read. Once for every packet.
    func decryptFirstBlock(_ source: inout ByteBuffer) throws {
        guard source.readableBytes >= 16 else { throw Broken.length }
        try source.withUnsafeMutableReadableBytes { bytes in
            try inbound.stream.apply(UnsafeMutableRawBufferPointer(rebasing: bytes[..<16]))
        }
    }

    /// `source` is one whole packet, its first block already readable, with
    /// the HMAC after it. What comes back is what the packet carries.
    func decryptAndVerifyRemainingPacket(_ source: inout ByteBuffer, sequenceNumber: UInt32) throws -> ByteBuffer {
        let packet = source.readableBytes - macBytes
        guard packet >= 16, packet % 16 == 0 else { throw Broken.length }
        try source.withUnsafeMutableReadableBytes { bytes in
            try inbound.stream.apply(UnsafeMutableRawBufferPointer(rebasing: bytes[16..<packet]))
        }
        // The HMAC is over the packet as it reads, with its number before it.
        let right: Bool = source.withUnsafeReadableBytes { bytes in
            let code = Self.code(inbound.macKey, sequenceNumber, UnsafeRawBufferPointer(rebasing: bytes[..<packet]))
            return Self.same(code, UnsafeRawBufferPointer(rebasing: bytes[packet...]))
        }
        guard right else { throw Broken.code }

        // Four bytes of length, one saying how much padding, what is carried, the padding.
        let start = source.readerIndex
        guard let padding = source.getInteger(at: start + 4, as: UInt8.self), padding >= 4 else {
            throw Broken.padding
        }
        let carried = packet - 5 - Int(padding)
        guard carried >= 0, let content = source.getSlice(at: start + 5, length: carried) else {
            throw Broken.padding
        }
        source.moveReaderIndex(to: source.writerIndex)
        return content
    }

    /// `destination` is one whole packet, readable; it leaves encrypted, with its HMAC after it.
    func encryptPacket(_ destination: inout ByteBuffer, sequenceNumber: UInt32) throws {
        let packet = destination.readableBytes
        guard packet >= 16, packet % 16 == 0 else { throw Broken.length }
        let code: [UInt8] = destination.withUnsafeReadableBytes { bytes in
            Self.code(outbound.macKey, sequenceNumber, bytes)
        }
        try destination.withUnsafeMutableReadableBytes { bytes in
            try outbound.stream.apply(bytes)
        }
        destination.writeBytes(code)
    }

    private static func code(_ key: SymmetricKey, _ sequenceNumber: UInt32, _ packet: UnsafeRawBufferPointer) -> [UInt8] {
        var hmac = HMAC<SHA256>(key: key)
        withUnsafeBytes(of: sequenceNumber.bigEndian) { hmac.update(data: $0) }
        hmac.update(data: packet)
        return Array(hmac.finalize())
    }

    /// Compared without stopping at the first difference.
    private static func same(_ code: [UInt8], _ other: UnsafeRawBufferPointer) -> Bool {
        guard code.count == other.count else { return false }
        var difference: UInt8 = 0
        for (index, byte) in code.enumerated() { difference |= byte ^ other[index] }
        return difference == 0
    }

    /// What can be wrong with a packet. Any of it ends the connection.
    enum Broken: Error, CustomStringConvertible {
        case system, keys, length, code, padding

        var description: String {
            switch self {
            case .system: return "this device's AES did not pass its check"
            case .keys: return "the keys for the line are not of the agreed size"
            case .length: return "a packet of an impossible length arrived"
            case .code: return "a packet was changed on the way (its check did not match)"
            case .padding: return "a packet was not put together as it must be"
            }
        }
    }

    private struct Direction {
        var stream: CounterMode
        var macKey: SymmetricKey
    }
}

final class SSHAES256CounterModeProtection: SSHCounterModeProtection {
    override class var cipherName: String { "aes256-ctr" }
    override class var keyBytes: Int { 32 }
}

final class SSHAES128CounterModeProtection: SSHCounterModeProtection {
    override class var cipherName: String { "aes128-ctr" }
    override class var keyBytes: Int { 16 }
}

/// AES in counter mode, as one stream that goes on from packet to packet.
/// What it is given is always whole blocks of 16 bytes.
private final class CounterMode {
    #if canImport(CommonCrypto)
    private var cryptor: CCCryptorRef?

    init(key: SymmetricKey, counter: [UInt8]) throws {
        let status = key.withUnsafeBytes { key in
            CCCryptorCreateWithMode(
                CCOperation(kCCEncrypt), CCMode(kCCModeCTR), CCAlgorithm(kCCAlgorithmAES), CCPadding(ccNoPadding),
                counter, key.baseAddress, key.count, nil, 0, 0, CCModeOptions(kCCModeOptionCTR_BE), &cryptor
            )
        }
        guard status == kCCSuccess, cryptor != nil else { throw SSHCounterModeProtection.Broken.keys }
    }

    deinit {
        if let cryptor { CCCryptorRelease(cryptor) }
    }

    /// Encrypts or decrypts (in counter mode the two are one) where the bytes lie.
    func apply(_ bytes: UnsafeMutableRawBufferPointer) throws {
        guard let cryptor, bytes.count % 16 == 0 else { throw SSHCounterModeProtection.Broken.length }
        var moved = 0
        let status = CCCryptorUpdate(cryptor, bytes.baseAddress, bytes.count, bytes.baseAddress, bytes.count, &moved)
        guard status == kCCSuccess, moved == bytes.count else { throw SSHCounterModeProtection.Broken.length }
    }
    #else
    // Not on an Apple device: this is how the file is tried out on Linux,
    // against real SSH servers. The apps never run it.
    private let key: SymmetricKey
    private var counter: [UInt8]

    init(key: SymmetricKey, counter: [UInt8]) throws {
        self.key = key
        self.counter = counter
    }

    func apply(_ bytes: UnsafeMutableRawBufferPointer) throws {
        guard bytes.count % 16 == 0 else { throw SSHCounterModeProtection.Broken.length }
        let out = try AES._CTR.encrypt(Data(bytes), using: key, nonce: try .init(nonceBytes: counter))
        bytes.copyBytes(from: out)
        // The counter is one number of 16 bytes: on by the blocks that were used.
        var carry = bytes.count / 16
        var index = 15
        while carry > 0, index >= 0 {
            carry += Int(counter[index])
            counter[index] = UInt8(carry & 0xff)
            carry >>= 8
            index -= 1
        }
    }
    #endif
}
