import SwiftUI

enum Screen: String, CaseIterable, Identifiable {
    case overview, ai, other, jobs, history
    var id: String { rawValue }
    var title: LocalizedStringResource {
        switch self {
        case .overview: "Overview"
        case .ai: "AI work"
        case .other: "Everything else"
        case .jobs: "Jobs"
        case .history: "History"
        }
    }
    var symbol: String {
        switch self {
        case .overview: "gauge.with.dots.needle.50percent"
        case .ai: "sparkles"
        case .other: "macwindow.on.rectangle"
        case .jobs: "list.number"
        case .history: "chart.xyaxis.line"
        }
    }
}

struct MainView: View {
    let monitor: Monitor
    let updates: Updates
    @State private var screen: Screen

    init(monitor: Monitor, updates: Updates, screen: Screen = .overview) {
        self.monitor = monitor
        self.updates = updates
        _screen = State(initialValue: screen)
    }

    var body: some View {
        NavigationSplitView {
            List(Screen.allCases, selection: Binding(get: { screen }, set: { screen = $0 ?? screen })) { item in
                Label { Text(item.title) } icon: { Image(systemName: item.symbol) }.tag(item)
            }
            .navigationSplitViewColumnWidth(min: 170, ideal: 190)
            .safeAreaInset(edge: .bottom) { SidebarFooter(monitor: monitor, updates: updates) }
        } detail: {
            Group {
                if monitor.isMissing, HeavyCommand.bundled != nil {
                    SetUpView(monitor: monitor)
                } else if let problem = monitor.problem {
                    ContentUnavailableView("Can't read Heavy", systemImage: "exclamationmark.triangle",
                                           description: Text(verbatim: problem))
                } else if !monitor.loaded {
                    ProgressView()
                } else {
                    switch screen {
                    case .overview: OverviewScreen(monitor: monitor)
                    case .ai: AIScreen(monitor: monitor)
                    case .other: OtherScreen(monitor: monitor)
                    case .jobs: JobsScreen(monitor: monitor)
                    case .history: HistoryScreen(monitor: monitor)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .navigationTitle(Text(screen.title))
        }
        .alert("Heavy", isPresented: Binding(get: { monitor.notice != nil }, set: { if !$0 { monitor.notice = nil } })) {
            Button("OK") {}
        } message: {
            Text(verbatim: monitor.notice ?? "")
        }
    }
}

/// The first time someone opens the app from the disk image, the command it reads isn't there yet.
struct SetUpView: View {
    let monitor: Monitor
    @State private var unticked: Set<String> = []

    private var chosen: [String] {
        monitor.agents.filter { $0.problem.isEmpty && !unticked.contains($0.key) }.map(\.key)
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                if let cat = Artwork.chunky {
                    Image(nsImage: cat).resizable().interpolation(.high).scaledToFit().frame(width: 140)
                        .accessibilityHidden(true)
                }
                Text("Set up Heavy").font(.title2.bold())
                if monitor.agents.isEmpty {
                    Text("Heavy found no coding agents on this Mac. You can add them later in Settings.")
                } else {
                    Text("Which of these should ask Heavy before starting big jobs?")
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(monitor.agents) { agent in
                            Toggle(isOn: Binding(get: { agent.problem.isEmpty && !unticked.contains(agent.key) },
                                                 set: { if $0 { unticked.remove(agent.key) } else { unticked.insert(agent.key) } })) {
                                AgentLabel(agent: agent)
                            }
                            .disabled(!agent.problem.isEmpty)
                        }
                    }
                    .toggleStyle(.checkbox)
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 10))
                }
                Button("Set up Heavy") {
                    Task { await monitor.setUpCommand(agents: monitor.agents.isEmpty ? nil : chosen) }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(monitor.settingUp || (!monitor.agents.isEmpty && chosen.isEmpty))
                Text("""
                    Heavy adds a section to each one's instructions and a check on its commands. It keeps copies of the \
                    files it changes, and you can change your mind in Settings. It also puts the heavy command in \
                    ~/.local/bin.
                    """)
                    .font(.callout).foregroundStyle(.secondary)
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: 460)
            .padding(24)
            .frame(maxWidth: .infinity)
        }
        .task { await monitor.readAgents() }
    }
}

/// An agent's name, and what the user should know before choosing it.
struct AgentLabel: View {
    let agent: CodingAgent

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: agent.name)
            Group {
                if !agent.problem.isEmpty {
                    Text("Can't be used yet: \(agent.problem)")
                } else {
                    if !agent.tried { Text("Not fully tested yet") }
                    if !agent.note.isEmpty { Text(verbatim: agent.note) }
                }
            }
            .font(.caption).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
        .multilineTextAlignment(.leading)
    }
}

private struct SidebarFooter: View {
    let monitor: Monitor
    let updates: Updates

    var body: some View {
        VStack(spacing: 6) {
            PowerSwitch(monitor: monitor).toggleStyle(.switch).controlSize(.small)
            if let cat = Artwork.chunky {
                Image(nsImage: cat).resizable().interpolation(.high).scaledToFit().frame(width: 96)
                    .opacity(monitor.machine.isOn ? 1 : 0.35)
                    .accessibilityHidden(true)
            }
            Text("Heavy \(AppVersion.number)").font(.caption.weight(.medium))
            Text("Build \(AppVersion.build)").font(.caption2).foregroundStyle(.secondary)
            if let release = updates.available {
                Link("Heavy \(release.version) is available", destination: release.htmlUrl).font(.caption.weight(.medium))
            }
            ReportButton().buttonStyle(.link).font(.caption)
            if let commandVersion = monitor.commandVersion, commandVersion != AppVersion.number {
                if HeavyCommand.bundled != nil, AppVersion.isOlder(commandVersion, than: AppVersion.number) {
                    Button("Update the heavy command") { Task { await monitor.setUpCommand() } }
                        .controlSize(.small)
                        .disabled(monitor.settingUp)
                } else {
                    Label("The heavy command is \(commandVersion). Install Heavy again so they match.", systemImage: "exclamationmark.triangle.fill")
                        .font(.caption2)
                }
            }
        }
        .textSelection(.enabled)
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(12)
    }
}

// MARK: Overview

struct OverviewScreen: View {
    let monitor: Monitor

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                StatRow(machine: monitor.machine, aiMb: monitor.aiMb,
                        waiting: monitor.active.count(where: \.isWaiting))
                AttentionCard(monitor: monitor)
                Card(title: "Memory over time") { HistoryCard(monitor: monitor, height: 220) }
                Card(title: "Using the most now") {
                    TopUsers(groups: Array((monitor.sessions + monitor.aiApps + monitor.openApps + monitor.background)
                        .sorted { $0.mb > $1.mb }.prefix(8)))
                }
            }
            .padding(20)
        }
        .background(Color(nsColor: .windowBackgroundColor))
    }
}

private struct StatRow: View {
    let machine: Machine
    let aiMb: Double
    let waiting: Int

    var body: some View {
        let level = Level(pressure: machine.pressure)
        HStack(spacing: 16) {
            StatTile(title: "Available", value: memoryText(machine.availableMb)) {
                Text("of \(memoryText(machine.totalMb))")
            }
            StatTile(title: "Memory pressure", value: String(localized: level.title)) {
                Label { Text("reported by macOS") } icon: { Image(systemName: level.symbol).foregroundStyle(level.color) }
            }
            StatTile(title: "Used by AI", value: memoryText(aiMb)) { Text("sessions, apps and jobs") }
            StatTile(title: "Swap", value: memoryText(machine.swapMb)) { Text("moved to disk") }
            StatTile(title: "Waiting", value: waiting.formatted()) { Text("jobs held by Heavy") }
        }
    }
}

private struct StatTile<Detail: View>: View {
    let title: LocalizedStringKey
    let value: String
    @ViewBuilder let detail: Detail

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.subheadline).foregroundStyle(.secondary)
            Text(verbatim: value).font(.title2.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.7)
            detail.font(.caption).foregroundStyle(.secondary).lineLimit(1)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 10))
        .accessibilityElement(children: .combine)
    }
}

private struct AttentionCard: View {
    let monitor: Monitor

    var body: some View {
        let skipped = monitor.sessions.filter(\.skippedHeavy)
        let asking = monitor.active.filter { $0.asked && !$0.approved && $0.state != "running" }
        let new = monitor.agents.filter(\.isUndecided)
        if !skipped.isEmpty || !asking.isEmpty || !monitor.machine.isOn || !new.isEmpty {
            Card(title: "Needs your attention") {
                if !monitor.machine.isOn {
                    Label("Heavy is off. Jobs start at once, without a memory check.", systemImage: "power")
                }
                ForEach(asking) { job in
                    Label("\(job.name) (#\(job.id)) can't start: \(job.note)", systemImage: "hand.raised.fill")
                }
                ForEach(skipped) { group in
                    Label("\(group.name) is using \(memoryText(group.looseMb)) without going through Heavy",
                          systemImage: "exclamationmark.triangle.fill")
                }
                if !new.isEmpty {
                    HStack {
                        Label("These don't use Heavy yet: \(new.map(\.name).formatted(.list(type: .and)))", systemImage: "plus.circle")
                        Spacer()
                        SettingsLink { Text("Choose…") }
                        Button("Not now") { Task { await monitor.use(new, on: false) } }
                    }
                    .controlSize(.small)
                }
            }
        }
    }
}

private struct TopUsers: View {
    let groups: [ProcessGroup]

    var body: some View {
        let most = groups.first?.mb ?? 1
        VStack(spacing: 8) {
            ForEach(groups) { group in
                HStack(spacing: 12) {
                    Text(verbatim: group.name).lineLimit(1).frame(width: 220, alignment: .leading)
                    GeometryReader { space in
                        RoundedRectangle(cornerRadius: 4)
                            .fill(group.kind == .other ? Color.seriesOther : .seriesAI)
                            .frame(width: max(3, space.size.width * group.mb / most))
                    }
                    .frame(height: 12)
                    Text(group.kind == .other ? "Not AI" : "AI").font(.caption).foregroundStyle(.secondary)
                        .frame(width: 44, alignment: .leading)
                    MemoryText(mb: group.mb).frame(width: 70, alignment: .trailing)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

// MARK: Process lists

struct AIScreen: View {
    let monitor: Monitor

    var body: some View {
        List {
            GroupSection(title: "Sessions", empty: "No AI sessions are running.", groups: monitor.sessions)
            GroupSection(title: "AI apps", empty: "No AI apps are running.", groups: monitor.aiApps)
        }
    }
}

struct OtherScreen: View {
    let monitor: Monitor

    var body: some View {
        List {
            GroupSection(title: "Open apps", empty: "No apps are open.", groups: monitor.openApps)
            GroupSection(title: "Running in the background", empty: "Nothing over 50 MB.",
                         groups: monitor.background.filter { $0.mb >= 50 })
        }
    }
}

private struct GroupSection: View {
    let title: LocalizedStringKey
    let empty: LocalizedStringKey
    let groups: [ProcessGroup]

    var body: some View {
        Section {
            if groups.isEmpty { Text(empty).foregroundStyle(.secondary) }
            ForEach(groups) { group in
                DisclosureGroup {
                    ForEach(group.processes) { process in
                        ProcessLine(process: process)
                    }
                    if group.count > group.processes.count {
                        Text("and \(group.count - group.processes.count) smaller ones").foregroundStyle(.secondary)
                    }
                } label: {
                    GroupLine(group: group)
                }
            }
        } header: {
            HStack {
                Text(title)
                Spacer()
                MemoryText(mb: groups.reduce(0) { $0 + $1.mb })
            }
        }
    }
}

private struct GroupLine: View {
    let group: ProcessGroup

    var body: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: group.name).lineLimit(1)
                if let session = group.session {
                    Text(verbatim: [session.agent, session.status, (session.cwd as NSString).lastPathComponent]
                        .filter { !$0.isEmpty }.joined(separator: " · "))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if group.jobMb > 0 {
                Label("\(memoryText(group.jobMb)) through Heavy", systemImage: "checkmark.seal").font(.caption)
            }
            if group.skippedHeavy {
                Label("\(memoryText(group.looseMb)) skipped Heavy", systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
            }
            Text("^[\(group.count) process](inflect: true)").font(.caption).foregroundStyle(.secondary)
            MemoryText(mb: group.mb).frame(width: 76, alignment: .trailing)
        }
        .padding(.vertical, 3)
    }
}

private struct ProcessLine: View {
    let process: ProcessRow

    var body: some View {
        HStack {
            Text(verbatim: process.name).lineLimit(1)
            Text(verbatim: "PID \(process.pid)").font(.caption).foregroundStyle(.secondary)
            if let job = process.job { Text("Heavy job #\(job)").font(.caption).foregroundStyle(.secondary) }
            Spacer()
            MemoryText(mb: process.mb).foregroundStyle(.secondary)
        }
    }
}

// MARK: Jobs

struct JobsScreen: View {
    let monitor: Monitor

    var body: some View {
        List {
            JobSection(title: "Running", empty: "Heavy isn't running anything.", monitor: monitor,
                       jobs: monitor.active.filter { !$0.isWaiting })
            JobSection(title: "Waiting", empty: "Nothing is waiting.", monitor: monitor,
                       jobs: monitor.active.filter(\.isWaiting))
            Section("Simulators and emulators") {
                if monitor.simulators.isEmpty { Text("None are open.").foregroundStyle(.secondary) }
                ForEach(monitor.simulators) { SimulatorLine(monitor: monitor, simulator: $0) }
            }
            JobSection(title: "Finished, cancelled and expired", empty: "No jobs yet.", monitor: monitor,
                       jobs: monitor.recent)
        }
    }
}

private struct SimulatorLine: View {
    let monitor: Monitor
    let simulator: Simulator

    private var symbol: String {
        if simulator.os.hasPrefix("visionOS") { "vision.pro" } else if simulator.os.hasPrefix("Android") { "candybarphone" } else { "iphone" }
    }

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).frame(width: 20)
            VStack(alignment: .leading) {
                Text(verbatim: "\(simulator.name) (\(simulator.os))")
                Text(verbatim: simulator.text).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if simulator.openedByHeavy && simulator.state != "closing" {
                Button("Keep for me") { Task { await monitor.keep(simulator) } }
                    .controlSize(.small)
                    .help("Heavy won't close this or lend it to another session")
            }
            Text(verbatim: memoryText(simulator.mb)).monospacedDigit()
        }
    }
}

private struct JobSection: View {
    let title: LocalizedStringKey
    let empty: LocalizedStringKey
    let monitor: Monitor
    let jobs: [Job]

    var body: some View {
        Section(title) {
            if jobs.isEmpty { Text(empty).foregroundStyle(.secondary) }
            let next = jobs.first { $0.state == "queued" }?.id
            ForEach(jobs) { job in
                VStack(alignment: .leading, spacing: 6) {
                    JobLine(job: job, sessionName: monitor.sessionNames[job.session])
                    if job.isWaiting || ["running", "serving", "lingering"].contains(job.state) {
                        JobButtons(monitor: monitor, job: job, canMoveUp: job.state == "queued" && job.id != next)
                    }
                }
            }
        }
    }
}

private struct JobButtons: View {
    let monitor: Monitor
    let job: Job
    let canMoveUp: Bool
    @State private var confirmingApprove = false
    @State private var confirmingCancel = false
    @State private var working = false

    var body: some View {
        HStack {
            if job.isWaiting && !job.approved {
                Button("Run anyway…", systemImage: "checkmark.circle") { confirmingApprove = true }
            }
            if job.isWaiting && job.approved { Text("Approved by you").font(.caption).foregroundStyle(.secondary) }
            if canMoveUp {
                Button("Move to front", systemImage: "arrow.up.to.line") { perform { await monitor.moveUp(job) } }
            }
            Button(job.isWaiting ? "Cancel…" : "Stop…", systemImage: "xmark.circle", role: .destructive) {
                confirmingCancel = true
            }
            if working { ProgressView().controlSize(.small) }
        }
        .controlSize(.small)
        .disabled(working)
        .padding(.leading, 32)
        .confirmationDialog("Run \(job.name) without waiting for memory?", isPresented: $confirmingApprove) {
            Button("Run anyway") { perform { await monitor.approve(job) } }
        } message: {
            Text("""
                It asked for \(memoryText(job.memMb)), and \(memoryText(monitor.machine.availableMb)) is available. \
                Your Mac may slow down. It still waits for any job that is already running.
                """)
        }
        .confirmationDialog(job.isWaiting ? "Cancel \(job.name)?" : "Stop \(job.name)?", isPresented: $confirmingCancel) {
            Button(job.isWaiting ? "Cancel the job" : "Stop the job", role: .destructive) {
                perform { await monitor.cancel(job) }
            }
            Button("Keep it", role: .cancel) {}
        } message: {
            if job.isWaiting { Text("It won't run. Its session will be told.") }
            else { Text("Anything it hasn't saved will be lost.") }
        }
    }

    private func perform(_ action: @escaping () async -> Void) {
        working = true
        Task {
            await action()
            working = false
        }
    }
}

private struct JobLine: View {
    let job: Job
    let sessionName: String?

    private var state: (LocalizedStringKey, String) {
        switch job.state {
        case "running": ("Running", "play.circle.fill")
        case "serving": ("Staying open", "infinity.circle")
        case "lingering": ("Closing down", "hourglass")
        case "queued": job.asked && !job.approved ? ("Needs your decision", "hand.raised.fill") : ("Waiting", "clock")
        case "parked" where !job.asked: ("Stopped waiting: its session has to act", "exclamationmark.triangle")
        case "parked": ("Needs your decision", "hand.raised.fill")
        case "done": ("Finished", "checkmark.circle")
        case "failed": ("Failed, exit code \(job.code ?? 1)", "xmark.circle")
        case "lost": ("Stopped while waiting", "moon.zzz")
        default: ("Cancelled", "minus.circle")
        }
    }

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: state.1).foregroundStyle(.secondary).frame(width: 20)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: "\(job.name)  #\(job.id)")
                Text(verbatim: [sessionName, job.folder].compactMap { $0 }.joined(separator: " · "))
                    .font(.caption).foregroundStyle(.secondary)
                if !job.note.isEmpty {
                    Text(verbatim: job.note).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 2) {
                Text(state.0)
                Text("asked for \(memoryText(job.memMb)), peaked at \(memoryText(job.peakMb))")
                    .font(.caption).foregroundStyle(.secondary)
                Text(Date(timeIntervalSince1970: job.ended ?? job.started ?? job.submitted),
                     format: .dateTime.weekday().hour().minute())
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .combine)
    }
}

// MARK: History

struct HistoryScreen: View {
    @Bindable var monitor: Monitor

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                Picker("Range", selection: $monitor.range) {
                    ForEach(HistoryRange.allCases) { range in Text(range.title).tag(range) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                Card(title: "Memory over time") { HistoryCard(monitor: monitor, height: 300) }
                Card(title: "Highest use in this period") {
                    Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 6) {
                        ForEach(monitor.history?.peaks ?? []) { peak in
                            GridRow {
                                Text(verbatim: peak.name).lineLimit(1)
                                Text(peak.kind == .other ? "Not AI" : "AI").foregroundStyle(.secondary)
                                Text(Date(timeIntervalSince1970: peak.time), format: .dateTime.weekday().hour().minute())
                                    .foregroundStyle(.secondary)
                                MemoryText(mb: peak.mb).gridColumnAlignment(.trailing)
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(20)
        }
        .background(Color(nsColor: .windowBackgroundColor))
    }
}
