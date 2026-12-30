import Darwin
import AppKit
import CoreGraphics
import Foundation

func fail(_ reason: String) -> Never {
    FileHandle.standardError.write(Data(("FAIL: " + reason + "\n").utf8))
    exit(1)
}

func normalWindow(for pid: pid_t) -> Bool? {
    guard let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
    ) as? [[String: Any]] else { return nil }
    // Never print or retain metadata from any other application.
    return windows.contains { window in
        guard let owner = window[kCGWindowOwnerPID as String] as? NSNumber,
              owner.int32Value == pid,
              let layer = window[kCGWindowLayer as String] as? NSNumber,
              layer.intValue == 0,
              let alpha = window[kCGWindowAlpha as String] as? NSNumber,
              alpha.doubleValue > 0,
              let raw = window[kCGWindowBounds as String] as? [String: Any],
              let frame = CGRect(dictionaryRepresentation: raw as CFDictionary)
        else { return false }
        return !frame.isNull && !frame.isInfinite && frame.width > 0 && frame.height > 0
    }
}

func tick() { RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.1)) }
func wait(for seconds: TimeInterval, _ body: () -> Bool) -> Bool {
    let deadline = ProcessInfo.processInfo.systemUptime + seconds
    repeat {
        if body() { return true }
        tick()
    } while ProcessInfo.processInfo.systemUptime < deadline
    return false
}

guard CommandLine.arguments.count == 4 else {
    fail("usage: observer EXECUTABLE PROFILE PRIVATE_DIRECTORY")
}
let executable = URL(fileURLWithPath: CommandLine.arguments[1]).resolvingSymlinksInPath()
let profile = CommandLine.arguments[2]
let root = CommandLine.arguments[3]
guard normalWindow(for: -1) != nil else { fail("no accessible WindowServer GUI session") }
let task = Process()
task.executableURL = URL(fileURLWithPath: "/usr/bin/sandbox-exec")
task.arguments = ["-f", profile, executable.path] // no app arguments
task.currentDirectoryURL = URL(fileURLWithPath: root, isDirectory: true)
task.environment = [
    "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
    "HOME": root + "/home",
    "TMPDIR": root + "/tmp",
    "XDG_DATA_HOME": root + "/data",
    "XDG_CACHE_HOME": root + "/cache",
    "XDG_CONFIG_HOME": root + "/config",
    "XDG_STATE_HOME": root + "/state",
    "LANG": "en_US.UTF-8"
]
task.standardInput = FileHandle.nullDevice
task.standardOutput = FileHandle.nullDevice
task.standardError = FileHandle.nullDevice
do { try task.run() } catch { fail("sandboxed application launch failed") }
let pid = task.processIdentifier
var result: String?
if !wait(for: 30, {
    guard task.isRunning else { return true }
    guard let application = NSRunningApplication(processIdentifier: pid),
          application.executableURL?.resolvingSymlinksInPath() == executable,
          normalWindow(for: pid) == true
    else { return false }
    return true
}) {
    result = "no matching normal visible window before deadline"
} else if !task.isRunning {
    result = "application exited before matching window"
} else if let app = NSRunningApplication(processIdentifier: pid),
          app.executableURL?.resolvingSymlinksInPath() == executable,
          normalWindow(for: pid) == true {
    print("Observed nonempty normal onscreen window of the launched executable.")
    // Normal AppKit quit request. Refusal/permission failure is a failed check.
    if !app.terminate() {
        result = "normal quit request refused"
    } else if !wait(for: 20, { !task.isRunning }) {
        result = "application did not exit after normal quit"
    } else if task.terminationReason != .exit || task.terminationStatus != 0 {
        result = "application did not exit normally with status zero"
    }
} else {
    result = "window or executable ownership verification failed"
}
if let reason = result {
    // Cleanup only our child process, never an arbitrary running application.
    if task.isRunning {
        task.terminate()
        _ = wait(for: 3, { !task.isRunning })
    }
    if task.isRunning {
        // This is cleanup after a failed test, not successful quit evidence.
        Darwin.kill(pid, SIGKILL)
        _ = wait(for: 3, { !task.isRunning })
    }
    fail(reason)
}
print("PASS: native app mapped an owned onscreen normal window and quit normally with exit 0.")
