import AppKit
import Observation

enum HistoryRange: Double, CaseIterable, Identifiable {
    case hour = 1, sixHours = 6, day = 24, week = 168
    var id: Double { rawValue }
    var title: LocalizedStringResource {
        switch self {
        case .hour: "1 hour"
        case .sixHours: "6 hours"
        case .day: "24 hours"
        case .week: "7 days"
        }
    }
}

struct Machine: Equatable {
    var availableMb = 0.0, totalMb = 0.0, swapMb = 0.0
    var pressure = 1
    var isOn = true
}

/// Reads Heavy every few seconds. Each view reads only the parts it shows.
@MainActor @Observable
final class Monitor {
    private(set) var machine = Machine()
    private(set) var sessions: [ProcessGroup] = []
    private(set) var aiApps: [ProcessGroup] = []
    private(set) var openApps: [ProcessGroup] = []
    private(set) var background: [ProcessGroup] = []
    private(set) var active: [Job] = []
    private(set) var simulators: [Simulator] = []
    private(set) var recent: [Job] = []
    private(set) var sessionNames: [String: String] = [:]
    private(set) var aiMb = 0.0
    private(set) var history: History?
    private(set) var agents: [CodingAgent] = []
    /// Memory that jobs must leave free. Missing while an older `heavy` command is installed.
    private(set) var reserveGb: Int?
    private(set) var problem: String?
    private(set) var isMissing = false
    private(set) var commandVersion: String?
    private(set) var settingUp = false
    /// Something to tell the user after they pressed a button.
    var notice: String?
    private(set) var loaded = false
    var range = HistoryRange.day {
        didSet { Task { await readHistory() } }
    }

    init() {
        Task {
            var round = 0
            while !Task.isCancelled {
                await readSnapshot()
                if round % 6 == 0 { await readHistory() }
                if round % 60 == 0 { await readAgents() }
                round += 1
                try? await Task.sleep(for: .seconds(5))
            }
        }
    }

    // These buttons are the user's own decisions, so they may touch any session's job.

    func approve(_ job: Job) async {
        await act(["approve", "\(job.id)"])
        if notice == nil, job.state == "parked" {
            let session = sessionNames[job.session] ?? "its session"
            notice = "Approved, but nothing is standing by to start it. Tell \(session): “resume heavy job \(job.id)”."
        }
    }

    func moveUp(_ job: Job) async { await act(["bump", "\(job.id)"]) }

    func cancel(_ job: Job) async { await act(["cancel", "\(job.id)", "--user-said-so"]) }

    func turn(on: Bool) async { await act(on ? ["on"] : ["off", "--user-said-so"]) }

    /// Undoes `turnOffUntilOpened`. If the user switched Heavy off themselves, it stays off.
    func appOpened() async {
        _ = try? await HeavyCommand.run(["on", "--app-opened"])
        await readSnapshot()
    }

    func turnOffUntilOpened() async throws { try await HeavyCommand.run(["off", "--until-app-opens", "--user-said-so"]) }

    /// Heavy won't close it or lend it out any more.
    func keep(_ simulator: Simulator) async { await act(["sim", "keep", simulator.udid]) }

    /// Installs or updates the command from the copy inside the app, like `heavy install` in a terminal.
    /// `agents` is the user's choice; without one, only the agents already using Heavy are refreshed.
    func setUpCommand(agents: [String]? = nil) async {
        guard let program = HeavyCommand.bundled, !settingUp else { return }
        settingUp = true
        defer { settingUp = false }
        do { try await HeavyCommand.run(["install"] + (agents.map { ["--agents", $0.joined(separator: ","), "--user-said-so"] } ?? []), program: program) } catch { notice = error.localizedDescription }
        await appOpened()
        await readAgents()
    }

    /// Asks the copy inside the app until the command is installed. Older commands don't know the question.
    func readAgents() async {
        let program = isMissing ? HeavyCommand.bundled ?? HeavyCommand.installed : HeavyCommand.installed
        agents = (try? await HeavyCommand.read([CodingAgent].self, ["agents", "--json"], program: program)) ?? []
    }

    /// Adds Heavy to these agents or takes it out, and remembers the answer.
    func use(_ agents: [CodingAgent], on: Bool) async {
        guard !agents.isEmpty else { return }
        await act(["agents", on ? "on" : "off"] + agents.map(\.key) + ["--user-said-so"])
        await readAgents()
    }

    func keepFree(_ gb: Int) async {
        reserveGb = gb
        await act(["reserve", "\(gb)G"])
    }

    private func act(_ arguments: [String]) async {
        notice = nil
        do { try await HeavyCommand.run(arguments) } catch { notice = error.localizedDescription }
        await readSnapshot()
    }

    func readSnapshot() async {
        do {
            let s = try await HeavyCommand.read(Snapshot.self, ["snapshot", "--record"])
            machine = Machine(availableMb: s.availableMb, totalMb: s.totalMb, swapMb: s.swapMb,
                              pressure: s.pressure, isOn: s.enabled)
            reserveGb = s.reserveMb.map { Int(($0 / 1024).rounded()) }
            sessions = s.groups.filter { $0.kind == .session }
            aiApps = s.groups.filter { $0.kind == .aiApp }
            let windowed = Set(NSWorkspace.shared.runningApplications
                .filter { $0.activationPolicy == .regular }
                .compactMap { $0.bundleURL?.deletingPathExtension().lastPathComponent })
            let other = s.groups.filter { $0.kind == .other }
            openApps = other.filter { windowed.contains($0.name) }
            background = other.filter { !windowed.contains($0.name) }
            active = s.active
            commandVersion = s.version
            simulators = s.simulators ?? []
            recent = s.recent
            for group in sessions {
                if let session = group.session { sessionNames[session.id] = session.name }
            }
            aiMb = (sessions + aiApps).reduce(0) { $0 + $1.mb }
            problem = nil
            isMissing = false
            loaded = true
        } catch {
            if case HeavyError.notInstalled = error { isMissing = true } else { isMissing = false }
            problem = error.localizedDescription
        }
    }

    private func readHistory() async {
        let wanted = range
        guard let result = try? await HeavyCommand.read(History.self, ["history", "--hours", "\(wanted.rawValue)"]),
              wanted == range else { return }
        history = result
    }
}
