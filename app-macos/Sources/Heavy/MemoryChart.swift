import Charts
import SwiftUI

/// Memory by owner over time. Breaks where the app wasn't running, since nothing was recorded.
struct MemoryChart: View {
    let history: History
    @State private var hovered: Sample?

    private struct Band: Identifiable {
        let id: String, series: String, color: Color, date: Date, low: Double, high: Double
    }

    private var bands: [Band] {
        var result: [Band] = [], run = 0, last: Double?
        for s in history.samples {
            if let last, s.time - last > max(60, history.bucketSeconds * 3) { run += 1 }
            last = s.time
            var base = 0.0
            for (name, mb, color) in [("AI", s.aiMb, Color.seriesAI), ("Jobs", s.jobsMb, .seriesJobs),
                                      ("Other", s.otherMb, .seriesOther)] {
                result.append(Band(id: "\(name)\(s.time)", series: "\(name)-\(run)", color: color, date: s.date,
                                   low: base / 1024, high: (base + mb) / 1024))
                base += mb
            }
        }
        return result
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 16) {
                LegendItem(title: "AI sessions and apps", color: .seriesAI)
                LegendItem(title: "Jobs run by Heavy", color: .seriesJobs)
                LegendItem(title: "Everything else", color: .seriesOther)
            }
            Chart {
                ForEach(bands) { band in
                    AreaMark(x: .value("Time", band.date), yStart: .value("From", band.low),
                             yEnd: .value("To", band.high), series: .value("Series", band.series))
                        .foregroundStyle(band.color)
                }
                if let hovered {
                    RuleMark(x: .value("Time", hovered.date))
                        .foregroundStyle(.secondary)
                        .lineStyle(StrokeStyle(lineWidth: 1))
                        .annotation(position: .top, overflowResolution: .init(x: .fit(to: .chart), y: .fit(to: .chart))) {
                            SampleTip(sample: hovered)
                        }
                }
            }
            .chartYAxisLabel("GB, including compressed and swapped")
            .chartOverlay { proxy in
                GeometryReader { geometry in
                    Rectangle().fill(.clear).contentShape(.rect).onContinuousHover { phase in
                        guard case .active(let point) = phase, let frame = proxy.plotFrame,
                              let date: Date = proxy.value(atX: point.x - geometry[frame].minX) else {
                            hovered = nil
                            return
                        }
                        let time = date.timeIntervalSince1970
                        hovered = history.samples.min { abs($0.time - time) < abs($1.time - time) }
                    }
                }
            }
            .accessibilityLabel("Memory over time by owner")
        }
    }
}

private struct LegendItem: View {
    let title: LocalizedStringKey
    let color: Color
    var body: some View {
        HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 2).fill(color).frame(width: 10, height: 10)
            Text(title).font(.caption).foregroundStyle(.secondary)
        }
    }
}

private struct SampleTip: View {
    let sample: Sample
    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 3) {
            Text(sample.date, format: .dateTime.weekday().hour().minute()).font(.caption.bold())
            GridRow { Text("Everything else"); MemoryText(mb: sample.otherMb) }
            GridRow { Text("Jobs run by Heavy"); MemoryText(mb: sample.jobsMb) }
            GridRow { Text("AI sessions and apps"); MemoryText(mb: sample.aiMb) }
            Divider()
            GridRow { Text("Available"); MemoryText(mb: sample.availableMb) }
            GridRow { Text("Swap"); MemoryText(mb: sample.swapMb) }
        }
        .font(.caption)
        .padding(8)
        .fixedSize()
        .background(.regularMaterial, in: .rect(cornerRadius: 6))
    }
}

struct HistoryCard: View {
    let monitor: Monitor
    let height: Double

    var body: some View {
        if let history = monitor.history, history.samples.count > 1 {
            MemoryChart(history: history).frame(height: height)
        } else {
            ContentUnavailableView("Collecting history", systemImage: "chart.xyaxis.line",
                                   description: Text("Heavy records memory every 10 seconds while this app is open."))
                .frame(height: height)
        }
    }
}
