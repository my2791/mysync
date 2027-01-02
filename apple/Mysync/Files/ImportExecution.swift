import ActivityKit
import BackgroundTasks
import UIKit
import MysyncCore

/// iOS 26 supplies the Live Activity and its stop button. Do not show a
/// second activity when the system accepts the continued processing request.
@MainActor
final class ImportExecution {
    static let shared = ImportExecution()
    private let identifier = Bundle.main.bundleIdentifier! + ".import.folder"
    private var registered = false
    private var pending = false
    private var stop: (() -> Void)?
    private var publish: ((Int64, String) -> Void)?
    private var complete: ((Bool) -> Void)?
    private var value: Int64 = 0
    private var detail = ""
    private var lastUpdate = Date.distantPast
    private var scanning = true
    private var previousIdleSetting = false
    private var grace = UIBackgroundTaskIdentifier.invalid

    func register() {
        #if compiler(>=6.2)
        if #available(iOS 26.0, *) {
            registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { task in
                Task { @MainActor in self.accept(task) }
            }
        }
        #endif
    }

    #if compiler(>=6.2)
    @available(iOS 26.0, *)
    private func accept(_ task: BGTask) {
        guard pending, let job = task as? BGContinuedProcessingTask else {
            task.setTaskCompleted(success: false)
            return
        }
        pending = false
        job.progress.totalUnitCount = 10000
        job.expirationHandler = {
            Task { @MainActor in
                guard self.activeTask === job else { return }
                self.stop?()
                self.finish(success: false)
            }
        }
        activeTask = job
        publish = { value, detail in
            job.progress.completedUnitCount = value
            job.updateTitle("Importing folder", subtitle: detail)
        }
        complete = { success in
            job.expirationHandler = nil
            if success { job.progress.completedUnitCount = 10000 }
            job.setTaskCompleted(success: success)
        }
        publish?(value, detail)
        endGrace()
    }
    #endif
    private weak var activeTask: BGTask?

    func begin(stop: @escaping () -> Void) {
        self.stop = stop
        previousIdleSetting = UIApplication.shared.isIdleTimerDisabled
        UIApplication.shared.isIdleTimerDisabled = true
        value = 0
        detail = "Scanning folder"
        scanning = true
        lastUpdate = .distantPast
        #if compiler(>=6.2)
        if #available(iOS 26.0, *), registered {
            let request = BGContinuedProcessingTaskRequest(identifier: identifier, title: "Importing folder", subtitle: detail)
            request.strategy = .fail
            do {
                try BGTaskScheduler.shared.submit(request)
                pending = true
                return
            } catch { /* Keep importing in the foreground. */ }
        }
        #endif
        startActivity()
    }

    // iOS can defer transfers started in a background session. Use the
    // ordinary transport while we have execution time, including while
    // waiting for the accepted continued task to call its launch handler.
    var needsBackgroundTransfer: Bool {
        guard UIApplication.shared.applicationState == .background,
              !pending, activeTask == nil else { return false }
        return grace == .invalid || UIApplication.shared.backgroundTimeRemaining <= 5
    }

    func leaving() {
        guard stop != nil, activeTask == nil, grace == .invalid else { return }
        grace = UIApplication.shared.beginBackgroundTask(withName: "Folder import") {
            self.endGrace()
        }
    }

    private func endGrace() {
        guard grace != .invalid else { return }
        UIApplication.shared.endBackgroundTask(grace)
        grace = .invalid
    }

    func update(_ p: FolderImport.Progress, fraction: Double) {
        guard stop != nil, !p.current.isEmpty else { return }
        let now = Date()
        guard scanning != p.scanning || now.timeIntervalSince(lastUpdate) >= 1 else { return }
        scanning = p.scanning
        lastUpdate = now
        if p.scanning {
            detail = "Scanning · \(p.total) files found"
        } else {
            value = min(9999, Int64(10000 * p.fraction(currentFile: fraction)))
            detail = "File \(p.processed + 1) of \(p.total)"
        }
        publish?(value, detail)
    }

    func finish(success: Bool) {
        guard stop != nil else { return }
        stop = nil
        if pending { BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier) }
        pending = false
        complete?(success)
        activeTask = nil
        complete = nil
        publish = nil
        endGrace()
        UIApplication.shared.isIdleTimerDisabled = previousIdleSetting
    }
}

extension ImportExecution {
    func clearOldActivities() {
        if #available(iOS 16.2, *) {
            for activity in Activity<ImportAttributes>.activities {
                Task { await activity.end(nil, dismissalPolicy: .immediate) }
            }
        }
    }

    private func startActivity() {
        guard #available(iOS 16.2, *), ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        func content(_ units: Int64, _ text: String) -> ActivityContent<ImportAttributes.ContentState> {
            ActivityContent(state: .init(units: units, detail: text), staleDate: Date().addingTimeInterval(90))
        }
        guard let activity = try? Activity.request(attributes: ImportAttributes(), content: content(0, detail), pushType: nil)
        else { return }
        publish = { units, text in
            Task { await activity.update(content(units, text)) }
        }
        complete = { _ in Task { await activity.end(nil, dismissalPolicy: .immediate) } }
    }
}
