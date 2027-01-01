namespace Heavy.Core;

/// <summary>The arithmetic of the chart. The app only draws what this returns.</summary>
public static class Chart
{
    private const double Day = 86400;
    public static readonly string[] Legend = ["AI sessions and apps", "Jobs run by Heavy", "Everything else"];

    /// <summary>In the order they are stacked, from the bottom.</summary>
    public static double[] Parts(Sample s) => [s.AiMb, s.JobsMb, s.OtherMb];
    public static double TotalGb(Sample s) => Parts(s).Sum() / 1024;

    /// <summary>Stretches without a gap. Nothing was recorded where samples are far apart.</summary>
    public static List<Range> Runs(IReadOnlyList<double> times, double bucketSeconds)
    {
        var limit = Math.Max(60, bucketSeconds * 3);
        List<Range> runs = [];
        for (int i = 1, start = 0; i <= times.Count; i++)
        {
            if (i < times.Count && times[i] - times[i - 1] <= limit) continue;
            runs.Add(start..i);
            start = i;
        }
        return runs;
    }

    /// <summary>From 0 to at least `max` GB in at most five round steps. Never less than 1 GB in all.</summary>
    public static List<double> AmountTicks(double max)
    {
        max = Math.Max(1, max);
        var rough = max / 5;
        var ten = Math.Pow(10, Math.Floor(Math.Log10(rough)));
        var step = Math.Max(0.5, new[] { 1.0, 2, 5, 10 }.Select(n => n * ten).FirstOrDefault(s => s >= rough * (1 - 1e-9), rough));
        return [.. Enumerable.Range(0, (int)Math.Ceiling(max / step - 1e-9) + 1).Select(i => i * step)];
    }

    /// <summary>At most `most` round local times between `start` and `end`: midnights when that is more than two days.
    /// When no round time falls in between, just the start.</summary>
    public static List<double> TimeTicks(double start, double end, int most, Func<double, double> offset)
    {
        double[] steps = [60, 300, 600, 900, 1800, 3600, 7200, 10800, 14400, 21600, 43200, Day, 2 * Day];
        most = Math.Max(1, most);
        var span = end - start;
        var least = span > 2 * Day ? Day : 0;
        var step = steps.FirstOrDefault(s => s >= least && span / s <= most, Math.Max(1, Math.Ceiling(span / most / Day)) * Day);
        List<double> ticks = [];
        for (var i = Math.Ceiling((start + offset(start)) / step); ticks.Count < most; i++)
        {
            // The clocks may change on the way, so each tick asks for its own offset.
            var time = i * step;
            time -= offset(time - offset(start));
            if (time > end) break;
            if (time >= start) ticks.Add(time);
        }
        return ticks.Count == 0 ? [start] : ticks;
    }

    public static double UtcOffset(double time) =>
        TimeZoneInfo.Local.GetUtcOffset(DateTimeOffset.FromUnixTimeMilliseconds((long)(time * 1000))).TotalSeconds;

    /// <summary>Which sample is closest to this moment, or -1.</summary>
    public static int Nearest(IReadOnlyList<Sample> samples, double time)
    {
        var best = -1;
        for (var i = 0; i < samples.Count; i++)
            if (best < 0 || Math.Abs(samples[i].Time - time) < Math.Abs(samples[best].Time - time)) best = i;
        return best;
    }

    /// <summary>Right of the line where it fits, otherwise left of it, and always inside.</summary>
    public static double TipLeft(double x, double tip, double width) =>
        Math.Max(0, Math.Min(width - tip, x + 8 + tip <= width ? x + 8 : x - 8 - tip));

    /// <summary>Where things go in an area of the screen.</summary>
    public readonly record struct Area(double Left, double Top, double Right, double Bottom, double Start, double End, double TopGb)
    {
        public double X(double time) => Left + (time - Start) / Math.Max(1, End - Start) * (Right - Left);
        public double Y(double gb) => Bottom - gb / TopGb * (Bottom - Top);
        public double Time(double x) => Start + (x - Left) / (Right - Left) * (End - Start);
    }

    /// <summary>The outlines to fill for one of the three parts, one for each stretch without a gap.</summary>
    public static List<List<(double X, double Y)>> Outlines(History history, int part, Area area)
    {
        List<List<(double, double)>> result = [];
        foreach (var range in Runs([.. history.Samples.Select(s => s.Time)], history.BucketSeconds))
        {
            var run = history.Samples[range];
            // A lone sample would have no width, so every stretch is at least 2 pixels wide.
            var (first, last) = (area.X(run[0].Time), area.X(run[^1].Time));
            var widen = last - first < 2 ? 1 : 0;
            double Stacked(Sample s, int parts) => area.Y(Parts(s).Take(parts).Sum() / 1024);
            List<(double, double)> points = [(first - widen, Stacked(run[0], part + 1))];
            points.AddRange(run.Select(s => (area.X(s.Time), Stacked(s, part + 1))));
            points.Add((last + widen, Stacked(run[^1], part + 1)));
            points.Add((last + widen, Stacked(run[^1], part)));
            points.AddRange(Enumerable.Reverse(run).Select(s => (area.X(s.Time), Stacked(s, part))));
            points.Add((first - widen, Stacked(run[0], part)));
            result.Add(points);
        }
        return result;
    }
}
