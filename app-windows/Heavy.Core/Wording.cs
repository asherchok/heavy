using System.Globalization;
using System.Reflection;

namespace Heavy.Core;

/// <summary>The words that several screens share. They are the same as in the Mac and Linux apps.</summary>
public static class Wording
{
    public static readonly string Version =
        typeof(Wording).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion ?? "dev";

    public static string Memory(double mb)
    {
        mb += 0.0; // an empty sum may be -0
        return mb >= 1000 ? $"{(mb / 1024).ToString("F1", CultureInfo.CurrentCulture)} GB" : $"{mb.ToString("F0", CultureInfo.CurrentCulture)} MB";
    }

    /// <summary>Local day and time in the user's own format, such as "Mon 14:05".</summary>
    public static string Time(double epoch) => Local(epoch, "ddd ") + Local(epoch, "t");

    public static string Local(double epoch, string format) =>
        DateTimeOffset.FromUnixTimeMilliseconds((long)(epoch * 1000)).LocalDateTime.ToString(format, CultureInfo.CurrentCulture);

    public static string LastPart(string path) => path.TrimEnd('/', '\\').Split('/', '\\')[^1];

    public static string AndList(IReadOnlyList<string> names) => names.Count < 3
        ? string.Join(" and ", names)
        : $"{string.Join(", ", names.Take(names.Count - 1))} and {names[^1]}";

    public static string KindName(Kind kind) => kind == Kind.Other ? "Not AI" : "AI";

    /// <summary>What the user should know before choosing this agent.</summary>
    public static string About(Agent agent) => agent.Problem.Length > 0
        ? $"Can’t be used yet: {agent.Problem}"
        : string.Join("\n", new[] { agent.Tried ? "" : "Not fully tested yet", agent.Note }.Where(t => t.Length > 0));

    /// <summary>The session, how many processes, and how its jobs were started.</summary>
    public static string About(Group g)
    {
        List<string> parts = [];
        if (g.Session is { } s) parts.AddRange([s.Agent, s.Status, LastPart(s.Cwd)]);
        parts.Add(g.Count == 1 ? "1 process" : $"{g.Count} processes");
        var text = string.Join(" · ", parts.Where(p => p.Length > 0));
        List<string> heavy = [];
        if (g.JobMb > 0) heavy.Add($"{Memory(g.JobMb)} through Heavy");
        if (g.SkippedHeavy) heavy.Add($"{Memory(g.LooseMb)} skipped Heavy");
        return heavy.Count == 0 ? text : $"{text}\n{string.Join(" · ", heavy)}";
    }

    public static string KeepFree(int gb) => $"Keep {gb} GB free";

    public static string AboutKeepFree(int total, int reserve) =>
        $"Jobs run side by side until {Math.Max(0, total - reserve)} of {total} GB is in use. The rest wait. "
        + "A smaller number fits more jobs but leaves less for your own apps.";
}

public enum Level { Normal, Tight, Critical }

public static class Levels
{
    public static Level Of(int pressure) => pressure >= 4 ? Level.Critical : pressure >= 2 ? Level.Tight : Level.Normal;
}

/// <summary>Something on the first screen that needs the user.</summary>
public sealed record Notice(Notice.Sort Is, string Text)
{
    public enum Sort { Off, Decision, Warning }

    public static List<Notice> From(Snapshot s, bool loaded)
    {
        List<Notice> list = [];
        if (loaded && !s.Enabled) list.Add(new(Sort.Off, "Heavy is off. Jobs start at once, without a memory check."));
        foreach (var j in s.Active.Where(j => j.Asked && !j.Approved && j.State != "running"))
            list.Add(new(Sort.Decision, $"{j.Name} (#{j.Id}) can’t start: {j.Note}"));
        foreach (var g in s.Groups.Where(g => g.Kind == Kind.Session && g.SkippedHeavy))
            list.Add(new(Sort.Warning, $"{g.Name} is using {Wording.Memory(g.LooseMb)} without going through Heavy"));
        return list;
    }
}

/// <summary>A question before something that can't be undone. Escape and closing it mean no.</summary>
public sealed record Question(string Title, string Text, string No, string Yes)
{
    public static Question Approve(Job job, double availableMb) => new(
        $"Run {job.Name} without waiting for memory?",
        $"It asked for {Wording.Memory(job.MemMb)}, and {Wording.Memory(availableMb)} is available. Your computer may slow down. "
        + "It still waits for any job that is already running.", "Cancel", "Run anyway");

    public static Question Cancel(Job job) => job.IsWaiting
        ? new($"Cancel {job.Name}?", "It won’t run. Its session will be told.", "Keep it", "Cancel the job")
        : new($"Stop {job.Name}?", "Anything it hasn’t saved will be lost.", "Keep it", "Stop the job");

    public static Question Quit(int waiting) => new(
        "Keep Heavy managing jobs in the background?",
        waiting == 0
            ? "Heavy works without this app. If you turn it off, jobs start without a memory check until you open the app again."
            : $"Heavy works without this app. If you turn it off, the jobs now waiting ({waiting}) all start at once.",
        "Turn it off", "Keep it on");
}
