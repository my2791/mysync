import Foundation

/// Aggregate elapsed times only. Multiple files can be in a phase at once,
/// so sums can exceed the import's wall time. No file or account identifiers.
public final class ImportTimings: @unchecked Sendable {
    public enum Phase: String, CaseIterable {
        case scan, read, encrypt, store, upload, refresh, finalSync
    }

    private let lock = NSLock()
    private var totals: [Phase: (seconds: TimeInterval, calls: Int)] = [:]
    private let started = ProcessInfo.processInfo.systemUptime

    public init() {}

    public func record(_ phase: Phase, since start: TimeInterval) {
        let elapsed = ProcessInfo.processInfo.systemUptime - start
        lock.lock()
        defer { lock.unlock() }
        let old = totals[phase] ?? (0, 0)
        totals[phase] = (old.0 + elapsed, old.1 + 1)
    }

    public var summary: String {
        lock.lock()
        defer { lock.unlock() }
        let elapsed = ProcessInfo.processInfo.systemUptime - started
        return (["wall_ms=\(Int(elapsed * 1000))"] + Phase.allCases.map { phase in
            let (seconds, calls) = totals[phase] ?? (0, 0)
            return "\(phase.rawValue)_ms=\(Int(seconds * 1000)) calls=\(calls)"
        }).joined(separator: " ")
    }
}
