import AppKit
import Observation

/// Looks on GitHub for a newer release. It only tells the user; it never downloads or installs anything.
@MainActor @Observable
final class Updates {
    static let automaticKey = "checkForUpdates"
    private static let latest = URL(string: "https://api.github.com/repos/asherchok/heavy/releases/latest")!

    private(set) var available: Release?
    private(set) var checking = false

    struct Release: Decodable, Equatable, Sendable {
        struct Asset: Decodable, Equatable, Sendable { var name: String }
        var tagName: String
        var htmlUrl: URL
        var assets: [Asset]
        var version: String { tagName.hasPrefix("v") ? String(tagName.dropFirst()) : tagName }

        /// A release may skip the Mac, when only another system needed it.
        func isUpdate(for current: String) -> Bool {
            assets.contains { $0.name == "heavy-macos.zip" } && Self.numbers(current).lexicographicallyPrecedes(Self.numbers(version))
        }

        private static func numbers(_ version: String) -> [Int] {
            let parts = version.split(separator: ".").map { Int($0) ?? 0 }
            return parts + Array(repeating: 0, count: max(0, 3 - parts.count))
        }
    }

    /// When the app opens and once a day after that, unless the user turned it off.
    func keepChecking() async {
        while !Task.isCancelled {
            if UserDefaults.standard.object(forKey: Self.automaticKey) as? Bool ?? true { try? await check() }
            try? await Task.sleep(for: .seconds(86400))
        }
    }

    func check() async throws {
        checking = true
        defer { checking = false }
        let (data, response) = try await URLSession(configuration: .ephemeral).data(from: Self.latest)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard status == 200 || status == 404 else { throw HeavyError.failed("GitHub answered with error \(status). Try again later.") }
        available = status == 404 ? nil : try Self.read(data).flatMap { $0.isUpdate(for: AppVersion.number) ? $0 : nil }
    }

    static func read(_ data: Data) throws -> Release? {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Release.self, from: data)
    }

    /// The user asked, so always give an answer.
    func checkAndTell() async {
        let alert = NSAlert()
        do {
            try await check()
            if let release = available {
                alert.messageText = String(localized: "Heavy \(release.version) is available")
                alert.informativeText = String(localized: "You have \(AppVersion.number). The download page says what changed and how to update.")
                alert.addButton(withTitle: String(localized: "Open the download page"))
                alert.addButton(withTitle: String(localized: "Later"))
            } else {
                alert.messageText = String(localized: "Heavy is up to date")
                alert.informativeText = String(localized: "You have \(AppVersion.number).")
            }
        } catch {
            alert.messageText = String(localized: "Couldn't check for updates")
            alert.informativeText = error.localizedDescription
        }
        NSApp.activate()
        if alert.runModal() == .alertFirstButtonReturn, let release = available { NSWorkspace.shared.open(release.htmlUrl) }
    }
}
