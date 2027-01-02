using System.Collections.ObjectModel;

namespace Heavy.Core;

public enum JobIcon { Running, StayingOpen, Closing, Waiting, Warning, Decision, Done, Failed, Asleep, Cancelled }

/// <summary>All that a job's row shows. A row changes only when this does.</summary>
public sealed record JobShown(Job Job, string? SessionName, bool CanMoveUp)
{
    public string Name => $"{Job.Name}  #{Job.Id}";
    public string Place => string.Join(" · ", new[] { SessionName ?? "", Wording.LastPart(Job.Cwd) }.Where(t => t.Length > 0));
    public string Note => Job.Note;
    public bool HasNote => Note.Length > 0;
    public string Memory => $"asked for {Wording.Memory(Job.MemMb)}, peaked at {Wording.Memory(Job.PeakMb)}";
    public string Time => Wording.Time(Job.Ended ?? Job.Started ?? Job.Submitted);
    public string State => StateOf(Job).Text;
    public JobIcon Icon => StateOf(Job).Icon;
    public string Spoken => string.Join(", ", new[] { Name, State, Place, Note, Memory, Time }.Where(t => t.Length > 0));

    public bool HasButtons => Job.IsWaiting || Job.State is "running" or "serving" or "lingering";
    public bool CanApprove => Job.IsWaiting && !Job.Approved;
    public bool IsApproved => Job.IsWaiting && Job.Approved;
    public string CancelText => Job.IsWaiting ? "Cancel…" : "Stop…";

    private static (string Text, JobIcon Icon) StateOf(Job job) => job.State switch
    {
        "running" => ("Running", JobIcon.Running),
        "serving" => ("Staying open", JobIcon.StayingOpen),
        "lingering" => ("Closing down", JobIcon.Closing),
        "queued" when !job.Asked || job.Approved => ("Waiting", JobIcon.Waiting),
        "parked" when !job.Asked => ("Stopped waiting: its session has to act", JobIcon.Warning),
        "queued" or "parked" => ("Needs your decision", JobIcon.Decision),
        "done" => ("Finished", JobIcon.Done),
        "failed" => ($"Failed, exit code {job.Code ?? 1}", JobIcon.Failed),
        "lost" => ("Stopped while waiting", JobIcon.Asleep),
        _ => ("Cancelled", JobIcon.Cancelled),
    };

    /// <summary>One section's jobs. Only a queued job behind another queued one can move to the front.</summary>
    public static List<JobShown> From(IEnumerable<Job> jobs, IReadOnlyDictionary<string, string> sessionNames)
    {
        var list = jobs.ToList();
        var next = list.FirstOrDefault(j => j.State == "queued")?.Id;
        return [.. list.Select(j => new JobShown(j, sessionNames.GetValueOrDefault(j.Session), j.State == "queued" && j.Id != next))];
    }
}

public sealed record SimulatorShown(Simulator Simulator)
{
    public string Name => $"{Simulator.Name} ({Simulator.Os})";
    public string Text => Simulator.Text;
    public string Memory => Wording.Memory(Simulator.Mb);
    public bool CanKeep => Simulator.CanKeep;
    public string Spoken => $"{Name}, {Text}, {Memory}";
}

public sealed record ProcessShown(string Name, string Detail, string Memory)
{
    public string Spoken => string.Join(", ", new[] { Name, Detail, Memory }.Where(t => t.Length > 0));
}

public sealed record GroupShown(Group Group)
{
    public string Name => Group.Name;
    public string About => Wording.About(Group);
    public string Memory => Wording.Memory(Group.Mb);
    public bool SkippedHeavy => Group.SkippedHeavy;
    public string Spoken => $"{Name}, {Memory}, {About.Replace("\n", ", ")}";

    public List<ProcessShown> Lines
    {
        get
        {
            var lines = Group.Processes.Select(p => new ProcessShown(
                p.Name, p.Job is { } job ? $"PID {p.Pid} · Heavy job #{job}" : $"PID {p.Pid}", Wording.Memory(p.Mb))).ToList();
            var more = Group.Count - Group.Processes.Count;
            if (more > 0) lines.Add(new($"and {more} smaller ones", "", ""));
            return lines;
        }
    }
}

/// <summary>A row of "Using the most now".</summary>
public sealed record BarShown(string Id, string Name, bool IsAi, string Kind, string Memory, double Share)
{
    public string Spoken => $"{Name}, {Kind}, {Memory}";

    public static List<BarShown> From(Snapshot s, int most = 8)
    {
        var groups = s.Groups.OrderByDescending(g => g.Mb).Take(most).ToList();
        var top = Math.Max(1, groups.FirstOrDefault()?.Mb ?? 1);
        return [.. groups.Select(g => new BarShown(g.Id, g.Name, g.Kind != Core.Kind.Other, Wording.KindName(g.Kind), Wording.Memory(g.Mb), g.Mb / top))];
    }
}

public static class Lists
{
    /// <summary>Makes `rows` follow `items` but keeps the row of everything that is still here, so that focus, open
    /// details and scrolling survive.</summary>
    public static void Follow<TRow, T>(this ObservableCollection<TRow> rows, IReadOnlyList<T> items,
        Func<TRow, T, bool> isFor, Func<T, TRow> make, Action<TRow, T> show)
    {
        for (var i = rows.Count - 1; i >= 0; i--)
            if (!items.Any(item => isFor(rows[i], item))) rows.RemoveAt(i);
        for (var i = 0; i < items.Count; i++)
        {
            var at = -1;
            for (var j = i; j < rows.Count && at < 0; j++) if (isFor(rows[j], items[i])) at = j;
            if (at < 0) rows.Insert(i, make(items[i]));
            else
            {
                if (at != i) rows.Move(at, i);
                show(rows[i], items[i]);
            }
        }
    }
}
