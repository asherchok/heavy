import SwiftUI

@main
struct HeavyApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        Window("Heavy", id: "main") {
            MainView(monitor: delegate.monitor, updates: delegate.updates).frame(minWidth: 820, minHeight: 520)
        }
        .defaultSize(width: 1040, height: 760)
        .commands {
            CommandGroup(replacing: .help) { ReportButton() }
            CommandGroup(after: .appInfo) { UpdateButton(updates: delegate.updates) }
        }
        Window("Report a problem", id: ReportView.id) { ReportView() }
            .windowResizability(.contentMinSize)
        // Stays when the window closes, so memory history keeps recording.
        MenuBarExtra {
            MenuContent(monitor: delegate.monitor, updates: delegate.updates)
        } label: {
            MenuBarCat(machine: delegate.monitor.machine)
        }
        Settings { SettingsView(monitor: delegate.monitor) }
    }
}

private struct MenuBarCat: View {
    let machine: Machine

    var body: some View {
        let level = Level(pressure: machine.pressure)
        if !machine.isOn, let cat = Artwork.menuOff {
            Image(nsImage: cat).accessibilityLabel("Heavy is off")
        } else if let cat = level == .normal ? Artwork.menuCalm : Artwork.menuFull {
            Image(nsImage: cat).accessibilityLabel(Text("Heavy, memory \(Text(level.title))"))
        } else {
            Label("Heavy", systemImage: "scalemass")
        }
    }
}

private struct MenuContent: View {
    let monitor: Monitor
    let updates: Updates
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Text("\(memoryText(monitor.machine.availableMb)) available")
        ForEach(monitor.active) { job in
            Text(verbatim: "\(job.isWaiting ? "…" : "▶") \(job.name)")
        }
        Divider()
        PowerSwitch(monitor: monitor)
        Divider()
        Button("Open Heavy") {
            openWindow(id: "main")
            NSApp.activate()
        }
        ReportButton()
        UpdateButton(updates: updates)
        SettingsLink()
        Button("Quit Heavy") { NSApp.terminate(nil) }
    }
}

private struct UpdateButton: View {
    let updates: Updates

    var body: some View {
        Button(updates.available.map { "Update to Heavy \($0.version)…" } ?? "Check for updates…") {
            Task { await updates.checkAndTell() }
        }
        .disabled(updates.checking)
    }
}

/// The same switch as `heavy on` and `heavy off`.
struct PowerSwitch: View {
    let monitor: Monitor

    var body: some View {
        Toggle(monitor.machine.isOn ? "Heavy is on" : "Heavy is off", isOn: Binding(get: { monitor.machine.isOn }, set: { on in
            Task { await monitor.turn(on: on) }
        }))
        .disabled(!monitor.loaded || monitor.problem != nil)
    }
}

/// What quitting the app does to Heavy itself, which works without the app.
enum QuitChoice: String, CaseIterable, Identifiable {
    case ask, keepOn, turnOff
    static let key = "quitChoice"
    var id: String { rawValue }
    var title: LocalizedStringResource {
        switch self {
        case .ask: "Ask every time"
        case .keepOn: "Keep managing jobs in the background"
        case .turnOff: "Turn Heavy off until the app opens again"
        }
    }
}

struct SettingsView: View {
    let monitor: Monitor
    @AppStorage(QuitChoice.key) private var choice = QuitChoice.ask
    @AppStorage(Updates.automaticKey) private var checks = true
    @State private var changing = false

    var body: some View {
        Form {
            Section {
                if monitor.agents.isEmpty { Text("No coding agents found").foregroundStyle(.secondary) }
                ForEach(monitor.agents) { agent in
                    Toggle(isOn: Binding(get: { agent.on }, set: { on in change(agent, on: on) })) { AgentLabel(agent: agent) }
                        .disabled(changing || monitor.isMissing || (!agent.on && !agent.problem.isEmpty))
                }
            } header: {
                Text("Coding agents that use Heavy")
            } footer: {
                Text("Restart open sessions after a change. An agent that is off can start big jobs without waiting for memory.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let reserve = monitor.reserveGb {
                let total = Int((monitor.machine.totalMb / 1024).rounded())
                Section {
                    Stepper("Keep \(reserve) GB free", value: Binding(get: { reserve }, set: { gb in Task { await monitor.keepFree(gb) } }),
                            in: 1...max(1, total / 2, reserve))
                        .disabled(monitor.isMissing)
                } header: {
                    Text("Memory")
                } footer: {
                    Text("Jobs run side by side until \(total - reserve) of \(total) GB is in use. The rest wait. A smaller number fits more jobs but leaves less for your own apps.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            Section {
                Picker("When I quit the app", selection: $choice) {
                    ForEach(QuitChoice.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.radioGroup)
                Toggle("Check GitHub for updates once a day", isOn: $checks)
            }
        }
        .formStyle(.grouped)
        .frame(width: 480)
        .frame(minHeight: 420, idealHeight: 640)
        .task { await monitor.readAgents() }
        .alert("Heavy", isPresented: Binding(get: { monitor.notice != nil }, set: { if !$0 { monitor.notice = nil } })) {
            Button("OK") {}
        } message: {
            Text(verbatim: monitor.notice ?? "")
        }
    }

    private func change(_ agent: CodingAgent, on: Bool) {
        changing = true
        Task {
            await monitor.use([agent], on: on)
            changing = false
        }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let monitor = Monitor()
    let updates = Updates()

    func applicationDidFinishLaunching(_ notification: Notification) {
        Task { await monitor.appOpened() }
        Task { await updates.keepChecking() }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        // Nothing to ask when Heavy is off or missing, and never hold up a restart or log out.
        guard monitor.loaded, monitor.problem == nil, monitor.machine.isOn, !Self.isSystemQuitting else { return .terminateNow }
        var choice = UserDefaults.standard.string(forKey: QuitChoice.key).flatMap(QuitChoice.init) ?? .ask
        if choice == .ask {
            guard let answer = ask() else { return .terminateCancel }
            choice = answer
        }
        guard choice == .turnOff else { return .terminateNow }
        Task {
            do {
                try await monitor.turnOffUntilOpened()
                sender.reply(toApplicationShouldTerminate: true)
            } catch {
                sender.reply(toApplicationShouldTerminate: false)
                monitor.notice = error.localizedDescription
            }
        }
        return .terminateLater
    }

    /// nil means don't quit.
    private func ask() -> QuitChoice? {
        let waiting = monitor.active.filter(\.isWaiting).count
        let alert = NSAlert()
        alert.messageText = String(localized: "Keep Heavy managing jobs in the background?")
        alert.informativeText = waiting == 0
            ? String(localized: "Heavy works without this app. If you turn it off, jobs start without a memory check until you open the app again.")
            : String(localized: "Heavy works without this app. If you turn it off, the jobs now waiting (\(waiting)) all start at once.")
        alert.addButton(withTitle: String(localized: "Keep it on"))
        alert.addButton(withTitle: String(localized: "Turn it off"))
        alert.addButton(withTitle: String(localized: "Cancel"))
        alert.showsSuppressionButton = true
        alert.suppressionButton?.title = String(localized: "Remember my choice")
        NSApp.activate()
        let answer: QuitChoice
        switch alert.runModal() {
        case .alertFirstButtonReturn: answer = .keepOn
        case .alertSecondButtonReturn: answer = .turnOff
        default: return nil
        }
        if alert.suppressionButton?.state == .on {
            UserDefaults.standard.set(answer.rawValue, forKey: QuitChoice.key)
        }
        return answer
    }

    private static var isSystemQuitting: Bool {
        let reason = NSAppleEventManager.shared().currentAppleEvent?.attributeDescriptor(forKeyword: AEKeyword(kAEQuitReason))
        return reason != nil
    }
}
