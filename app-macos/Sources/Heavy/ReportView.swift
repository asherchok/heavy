import SwiftUI
import UniformTypeIdentifiers

/// Makes a problem report the user can read, edit and save. It never sends anything.
struct ReportView: View {
    static let id = "report"
    @State private var note = ""
    @State private var justNow = true
    @State private var time = Date.now
    @State private var report = ""
    @State private var problem: String?
    @State private var working = false
    @State private var saving = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Form {
                TextField("What went wrong?", text: $note, prompt: Text("What you expected, and what happened instead"), axis: .vertical)
                    .lineLimit(3...6)
                Picker("When?", selection: $justNow) {
                    Text("In the last 2 hours").tag(true)
                    Text("Around a certain time").tag(false)
                }
                if !justNow {
                    DatePicker("Time", selection: $time, displayedComponents: .hourAndMinute)
                }
            }
            HStack {
                Text("Names, folders, commands and chats are left out. Nothing is sent.")
                    .font(.callout).foregroundStyle(.secondary)
                Spacer()
                Button(report.isEmpty ? "Make report" : "Make it again") { Task { await make() } }
                    .keyboardShortcut(.defaultAction)
                    .disabled(working)
            }
            if let problem {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
            }
            if !report.isEmpty {
                Text("Read it through before you share it. You can edit it here.").font(.headline)
                TextEditor(text: $report).font(.system(.caption, design: .monospaced)).border(.separator)
                HStack {
                    Spacer()
                    Button("Copy") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(report, forType: .string)
                    }
                    Button("Save…") { saving = true }
                }
            }
        }
        .padding(20)
        .frame(minWidth: 560, minHeight: report.isEmpty ? 220 : 520, alignment: .top)
        .fileExporter(isPresented: $saving, document: ReportFile(text: report), contentType: .markdown,
                      defaultFilename: "Heavy report") { result in
            if case .failure(let error) = result { problem = error.localizedDescription }
        }
    }

    private func make() async {
        working = true
        defer { working = false }
        do {
            report = try await Self.make(note: note, around: justNow ? nil : time)
            problem = nil
        } catch {
            problem = error.localizedDescription
        }
    }

    static func make(note: String, around: Date?) async throws -> String {
        var arguments = ["report", "--print", "--note=\(note)"]
        if let around {
            let clock = Calendar.current.dateComponents([.hour, .minute], from: around)
            arguments.append(String(format: "--around=%02d:%02d", clock.hour ?? 0, clock.minute ?? 0))
        }
        return String(decoding: try await HeavyCommand.run(arguments), as: UTF8.self)
    }
}

private extension UTType {
    static let markdown = UTType(filenameExtension: "md", conformingTo: .plainText) ?? .plainText
}

private struct ReportFile: FileDocument {
    static let readableContentTypes = [UTType.markdown]
    var text: String

    init(text: String) { self.text = text }
    init(configuration: ReadConfiguration) throws {
        text = String(decoding: configuration.file.regularFileContents ?? Data(), as: UTF8.self)
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}

struct ReportButton: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Button("Report a problem…") {
            openWindow(id: ReportView.id)
            NSApp.activate()
        }
    }
}
