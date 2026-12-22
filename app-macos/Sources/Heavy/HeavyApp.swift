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
        Settings { SettingsView() }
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

private struct SettingsView: View {
    @AppStorage(QuitChoice.key) private var choice = QuitChoice.ask
    @AppStorage(Updates.automaticKey) private var checks = true

    var body: some View {
        Form {
            Picker("When I quit the app", selection: $choice) {
                ForEach(QuitChoice.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.radioGroup)
            Toggle("Check GitHub for updates once a day", isOn: $checks)
        }
        .padding(20)
        .fixedSize()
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
