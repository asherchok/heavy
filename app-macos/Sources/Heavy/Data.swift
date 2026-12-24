import Foundation

struct Snapshot: Decodable, Equatable, Sendable {
    var availableMb, totalMb, swapMb: Double
    var pressure: Int
    var enabled: Bool
    var version: String?
    var groups: [ProcessGroup]
    var active: [Job]
    var recent: [Job]
    var simulators: [Simulator]?
    var reserveMb: Double?
}

struct Simulator: Decodable, Equatable, Identifiable, Sendable {
    var udid, name, os, state, text: String
    var mb: Double
    var openedByHeavy: Bool
    var id: String { udid }
}

struct ProcessGroup: Decodable, Equatable, Identifiable, Sendable {
    enum Kind: String, Decodable, Sendable { case session, aiApp = "ai_app", other }
    var id: String
    var kind: Kind
    var name: String
    var session: Session?
    var mb, jobMb, looseMb: Double
    var skippedHeavy: Bool
    var count: Int
    var processes: [ProcessRow]
}

struct Session: Decodable, Equatable, Sendable {
    var id, name, agent, cwd, status: String
}

struct ProcessRow: Decodable, Equatable, Identifiable, Sendable {
    var pid: Int
    var name: String
    var mb: Double
    var job: Int?
    var id: Int { pid }
}

struct Job: Decodable, Equatable, Identifiable, Sendable {
    var id: Int
    var name, cwd, session, state, note: String
    var memMb, peakMb, submitted: Double
    var started, ended: Double?
    var code: Int?
    var asked, approved, exclusive: Bool

    var isWaiting: Bool { state == "queued" || state == "parked" }
    var folder: String { (cwd as NSString).lastPathComponent }
}

/// A coding agent on this Mac, as `heavy agents` reports it.
struct CodingAgent: Decodable, Equatable, Identifiable, Sendable {
    var key, name, note, problem: String
    var on, declined, tried: Bool
    var id: String { key }
    /// Heavy could be used here, and the user hasn't said yes or no.
    var isUndecided: Bool { !on && !declined && problem.isEmpty }
}

struct History: Decodable, Equatable, Sendable {
    var bucketSeconds: Double
    var samples: [Sample]
    var peaks: [Peak]
}

struct Sample: Decodable, Equatable, Sendable {
    var time, availableMb, swapMb, jobsMb, aiMb, otherMb: Double
    var pressure: Int
    var date: Date { Date(timeIntervalSince1970: time) }
}

struct Peak: Decodable, Equatable, Identifiable, Sendable {
    var name: String
    var kind: ProcessGroup.Kind
    var mb, time: Double
    var id: String { kind.rawValue + name }
}

enum HeavyError: LocalizedError {
    case notInstalled, failed(String)

    var errorDescription: String? {
        switch self {
        case .notInstalled: "The heavy command isn't installed. Get it from github.com/asherchok/heavy."
        case .failed(let why): why
        }
    }
}

/// All rules live in the `heavy` command; the app only reads what it reports.
enum HeavyCommand {
    static let installed = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/bin/heavy")

    /// The copy inside the app, which can install itself. Development builds may not have one.
    static let bundled: URL? = {
        let url = Bundle.main.bundleURL.appending(path: "Contents/Helpers/heavy")
        return FileManager.default.isExecutableFile(atPath: url.path) ? url : nil
    }()

    static func read<T: Decodable & Sendable>(_ type: T.Type, _ arguments: [String], program: URL = installed) async throws -> T {
        let data = try await run(arguments, program: program)
        return try await Task.detached(priority: .utility) {
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            return try decoder.decode(type, from: data)
        }.value
    }

    @discardableResult
    static func run(_ arguments: [String], program: URL = installed) async throws -> Data {
        try await Task.detached(priority: .utility) {
            guard FileManager.default.isExecutableFile(atPath: program.path) else { throw HeavyError.notInstalled }
            let process = Process(), output = Pipe(), errors = Pipe()
            process.executableURL = program
            process.arguments = arguments
            process.standardInput = FileHandle.nullDevice
            process.standardOutput = output
            process.standardError = errors
            try process.run()
            let data = try output.fileHandleForReading.readToEnd() ?? Data()
            let problem = try errors.fileHandleForReading.readToEnd() ?? Data()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                throw HeavyError.failed(String(decoding: problem, as: UTF8.self)
                    .replacingOccurrences(of: "[Heavy] ", with: "").trimmingCharacters(in: .whitespacesAndNewlines))
            }
            return data
        }.value
    }
}
