import Foundation
import Testing
@testable import Heavy

/// Presses the app's buttons against the real `heavy` command, with a throwaway queue and pretend
/// memory readings. Opens no windows.
@MainActor @Suite(.serialized)
final class ButtonTests {
    let folder = FileManager.default.temporaryDirectory.appending(path: "heavyapp-\(UUID().uuidString)")
    var started: [Process] = []

    init() throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try memory(5)
        for (name, value) in ["HEAVY_HOME": folder.path + "/h", "HEAVY_FAKE_AVAIL": folder.path + "/avail",
                              "HEAVY_POLL": "0.2", "HEAVY_PARK": "60"] { setenv(name, value, 1) }
        unsetenv("HEAVY_TICKET")
    }

    deinit {
        for p in started where p.isRunning { p.terminate(); p.waitUntilExit() }
        try? FileManager.default.removeItem(at: folder)
    }

    func memory(_ gb: Int) throws {
        try "\(gb) 1".write(to: folder.appending(path: "avail"), atomically: true, encoding: .utf8)
    }

    /// Submit a job as some other session would.
    func submit(_ mem: String, _ seconds: String, session: String) throws -> Process {
        let p = Process()
        p.executableURL = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/bin/heavy")
        p.arguments = ["run", "--mem", mem, "--name", session, "--", "sleep", seconds]
        p.environment = ProcessInfo.processInfo.environment.merging(["CLAUDE_CODE_SESSION_ID": session]) { $1 }
        p.standardError = FileHandle.nullDevice
        try p.run()
        started.append(p)
        return p
    }

    func job(_ monitor: Monitor, _ name: String, _ state: String) async throws -> Job {
        for _ in 0..<100 {
            await monitor.readSnapshot()
            if let job = (monitor.active + monitor.recent).first(where: { $0.name == name && $0.state == state }) {
                return job
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        Issue.record("\(name) never became \(state); problem: \(monitor.problem ?? "none")")
        throw CancellationError()
    }

    @Test func approveRunsABlockedJobAndStopEndsIt() async throws {
        let monitor = Monitor()
        let process = try submit("13G", "60", session: "big")
        await monitor.approve(try await job(monitor, "big", "queued"))
        #expect(monitor.notice == nil)
        await monitor.cancel(try await job(monitor, "big", "running"))
        #expect(monitor.notice == nil)
        _ = try await job(monitor, "big", "cancelled")
        process.waitUntilExit()
        #expect(process.terminationStatus == 130)
    }

    @Test func moveUpAndCancelWaitingJobs() async throws {
        try memory(20)
        let monitor = Monitor()
        _ = try submit("1G", "60", session: "running")
        _ = try await job(monitor, "running", "running")
        for name in ["first", "second"] {
            _ = try submit("1G", "0.1", session: name)
            _ = try await job(monitor, name, "queued")
        }
        await monitor.moveUp(try await job(monitor, "second", "queued"))
        #expect(monitor.active.filter(\.isWaiting).map(\.name) == ["second", "first"])
        await monitor.cancel(try await job(monitor, "first", "queued"))
        #expect(monitor.active.filter(\.isWaiting).map(\.name) == ["second"])
    }

    @Test func changingTheReserveLetsAWaitingJobStart() async throws {
        try memory(15)
        let monitor = Monitor()
        _ = try submit("13G", "60", session: "held")  // 13 and the usual 3 is more than 15
        _ = try await job(monitor, "held", "queued")
        #expect(monitor.reserveGb == 3)
        await monitor.keepFree(2)
        #expect(monitor.notice == nil)
        #expect(monitor.reserveGb == 2)
        _ = try await job(monitor, "held", "running")
    }

    @Test func switchAndQuitAndReopen() async throws {
        let monitor = Monitor()
        let waiting = try submit("13G", "0.1", session: "held")
        _ = try await job(monitor, "held", "queued")
        #expect(monitor.machine.isOn)
        await monitor.turn(on: false)
        #expect(!monitor.machine.isOn)
        waiting.waitUntilExit()  // nothing holds it back any more
        #expect(waiting.terminationStatus == 0)
        await monitor.appOpened()
        #expect(!monitor.machine.isOn)  // the user's own switch survives reopening
        await monitor.turn(on: true)
        #expect(monitor.machine.isOn)
        try await monitor.turnOffUntilOpened()
        await monitor.appOpened()
        #expect(monitor.machine.isOn)
    }

    @Test func reportCoversWhatHappened() async throws {
        let monitor = Monitor()
        let process = try submit("1G", "0.1", session: "private name")
        process.waitUntilExit()
        _ = try await job(monitor, "private name", "done")
        let recent = try await ReportView.make(note: "-- it \"broke\"\nbadly", around: nil)
        #expect(recent.contains("-- it \"broke\"\nbadly"))
        #expect(recent.contains("finished: exit code 0"))
        #expect(!recent.contains("private name"))
        let earlier = try await ReportView.make(note: "", around: .now.addingTimeInterval(-6 * 3600))
        #expect(earlier.contains("Nothing recorded"))
    }

    /// The command changes agents' settings in the home folder, so this gives it a throwaway one.
    @Test func choosingAgents() async throws {
        let home = folder.appending(path: "home"), files = FileManager.default
        for name in [".claude", ".codex", ".local/bin"] {
            try files.createDirectory(at: home.appending(path: name), withIntermediateDirectories: true)
        }
        try files.copyItem(at: HeavyCommand.installed, to: home.appending(path: ".local/bin/heavy"))
        let real = ProcessInfo.processInfo.environment["HOME"]
        let folders = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME", "OPENCODE_CONFIG_DIR"]
        folders.forEach { unsetenv($0) }
        setenv("HOME", home.path, 1)
        defer { if let real { setenv("HOME", real, 1) } }
        let monitor = Monitor()
        await monitor.readAgents()
        #expect(monitor.agents.map(\.key) == ["claude", "codex"])
        #expect(monitor.agents.filter(\.isUndecided).count == 2)
        let codex = try #require(monitor.agents.last)
        await monitor.use([codex], on: true)
        #expect(monitor.notice == nil)
        #expect(monitor.agents.map(\.on) == [false, true])
        #expect(files.fileExists(atPath: home.path + "/.codex/AGENTS.md"))
        await monitor.use([codex], on: false)
        #expect(!files.fileExists(atPath: home.path + "/.codex/AGENTS.md"))
        #expect(monitor.agents.last?.isUndecided == false)
    }

    @Test func aFailedButtonExplainsWhy() async throws {
        let monitor = Monitor()
        _ = try submit("13G", "1", session: "gone")
        let old = try await job(monitor, "gone", "queued")
        await monitor.cancel(old)
        await monitor.approve(old)
        #expect(monitor.notice == "#1 is not waiting")
    }
}
