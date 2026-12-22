import SwiftUI

extension Color {
    /// Chart colours, with separate steps chosen for light and dark backgrounds.
    static let seriesAI = Color(light: 0x257de0, dark: 0x338ced)
    static let seriesJobs = Color(light: 0xf47230, dark: 0xe76624)
    static let seriesOther = Color(light: 0x00b894, dark: 0x00a888)
    static let statusGood = Color(light: 0x0aac23, dark: 0x0aac23)
    static let statusWarning = Color(light: 0xfbb315, dark: 0xfbb315)
    static let statusCritical = Color(light: 0xdc3c3d, dark: 0xdc3c3d)

    private init(light: UInt32, dark: UInt32) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let hex = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light
            return NSColor(srgbRed: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255,
                           blue: Double(hex & 255) / 255, alpha: 1)
        })
    }
}

/// Pictures build_app.sh puts in the app; nil when running outside it.
@MainActor
enum Artwork {
    static let chunky = NSImage(named: "Chunky")
    static let menuCalm = menuBar("MenuBarCalm")
    static let menuFull = menuBar("MenuBarFull")
    static let menuOff = menuCalm.map { cat in
        let faded = NSImage(size: cat.size, flipped: false) { area in
            cat.draw(in: area, from: .zero, operation: .sourceOver, fraction: 0.35)
            return true
        }
        faded.isTemplate = true
        return faded
    }

    private static func menuBar(_ name: String) -> NSImage? {
        let image = NSImage(named: name)
        image?.isTemplate = true  // macOS colours it to suit the menu bar
        return image
    }
}

enum AppVersion {
    static let number = value("CFBundleShortVersionString")
    static let build = value("CFBundleVersion")

    static func isOlder(_ a: String, than b: String) -> Bool { parts(a).lexicographicallyPrecedes(parts(b)) }

    private static func parts(_ version: String) -> [Int] {
        let parts = version.split(separator: ".").map { Int($0) ?? 0 }
        return parts + Array(repeating: 0, count: max(0, 3 - parts.count))
    }

    private static func value(_ key: String) -> String {
        Bundle.main.object(forInfoDictionaryKey: key) as? String ?? "dev"
    }
}

func memoryText(_ mb: Double) -> String {
    mb >= 1000 ? "\((mb / 1024).formatted(.number.precision(.fractionLength(1)))) GB"
               : "\(mb.formatted(.number.precision(.fractionLength(0)))) MB"
}

struct MemoryText: View {
    let mb: Double
    var body: some View { Text(verbatim: memoryText(mb)).monospacedDigit() }
}

enum Level {
    case normal, tight, critical

    init(pressure: Int) { self = pressure >= 4 ? .critical : pressure >= 2 ? .tight : .normal }

    var title: LocalizedStringResource {
        switch self {
        case .normal: "Normal"
        case .tight: "Tight"
        case .critical: "Critical"
        }
    }
    var symbol: String {
        switch self {
        case .normal: "checkmark.circle.fill"
        case .tight: "exclamationmark.triangle.fill"
        case .critical: "xmark.octagon.fill"
        }
    }
    var color: Color {
        switch self {
        case .normal: .statusGood
        case .tight: .statusWarning
        case .critical: .statusCritical
        }
    }
}

struct Card<Content: View>: View {
    let title: LocalizedStringKey
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.headline)
            content
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 10))
    }
}
