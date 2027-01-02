using System.Globalization;
using System.Text.Json.Serialization.Metadata;

namespace Heavy.Core;

/// <summary>Reads Heavy every few seconds, tells the screens, and passes on what the user presses. Use it from one thread.</summary>
public sealed class Monitor(string installed, string? bundled)
{
    private Snapshot snapshot = Snapshot.Empty;
    private readonly Dictionary<string, string> sessionNames = [];

    /// <summary>The last good reading; empty until the first one.</summary>
    public Snapshot Snapshot => snapshot;
    public bool Loaded { get; private set; }
    public HeavyException? Problem { get; private set; }
    /// <summary>Session id to name, also for sessions that have ended since the app opened.</summary>
    public IReadOnlyDictionary<string, string> SessionNames => sessionNames;
    public IReadOnlyList<Agent> Agents { get; private set; } = [];
    public History? History { get; private set; }
    /// <summary>1, 6, 24 or 168.</summary>
    public int RangeHours { get; private set; } = 24;
    public bool SettingUp { get; private set; }

    public bool IsMissing => Problem is { IsNotInstalled: true };
    public bool IsReady => Loaded && Problem is null;
    public bool HasBundled => bundled is not null;
    public double AiMb => snapshot.Groups.Where(g => g.Kind != Kind.Other).Sum(g => g.Mb);
    public int WaitingCount => snapshot.Active.Count(j => j.IsWaiting);
    /// <summary>Memory that jobs must leave free. Missing while an older command is installed.</summary>
    public int? ReserveGb => snapshot.ReserveMb is { } mb ? (int)Math.Round(mb / 1024) : null;
    public int TotalGb => (int)Math.Round(snapshot.TotalMb / 1024);
    public int MostToKeepGb => MostToKeep(TotalGb, ReserveGb ?? 0);
    public static int MostToKeep(int total, int reserve) => Math.Max(1, Math.Max(total / 2, reserve));

    /// <summary>The installed command's version when it isn't the app's own.</summary>
    public string? OtherVersion => snapshot.Version is { } v && v != Wording.Version ? v : null;
    public bool CanUpdateCommand => OtherVersion is { } v && HasBundled && Updates.IsOlder(v, Wording.Version);

    public event Action? Changed;
    /// <summary>Something to tell the user after they pressed a button.</summary>
    public event Action<string>? Told;

    /// <summary>The regular readings, until the app ends.</summary>
    public async Task KeepReading()
    {
        for (var round = 0u; ; round++)
        {
            await ReadSnapshot();
            if (round % 6 == 0) await ReadHistory();
            if (round % 60 == 0) await ReadAgents();
            await Task.Delay(TimeSpan.FromSeconds(5));
        }
    }

    private static async Task<T> Read<T>(string program, JsonTypeInfo<T> type, params string[] arguments)
    {
        var text = await Command.Run(program, arguments);
        return await Task.Run(() => Json.Parse(text, type));
    }

    public async Task ReadSnapshot()
    {
        try
        {
            snapshot = await Read(installed, Json.Default.Snapshot, "snapshot", "--record");
            foreach (var s in snapshot.Groups.Select(g => g.Session).OfType<Session>()) sessionNames[s.Id] = s.Name;
            Loaded = true;
            Problem = null;
        }
        catch (HeavyException e)
        {
            Problem = e;
        }
        Changed?.Invoke();
    }

    public async Task ReadHistory()
    {
        var hours = RangeHours;
        try
        {
            var read = await Read(installed, Json.Default.History, "history", "--hours", hours.ToString(CultureInfo.InvariantCulture));
            if (hours != RangeHours) return;
            History = read;
            Changed?.Invoke();
        }
        catch (HeavyException) { } // the snapshot says what is wrong
    }

    /// <summary>Asks the copy that came with the app until the command is installed.</summary>
    public async Task ReadAgents()
    {
        try { Agents = await Read(IsMissing ? bundled ?? installed : installed, Json.Default.ListAgent, "agents", "--json"); }
        catch (HeavyException) { Agents = []; }
        Changed?.Invoke();
    }

    public async Task SetRange(int hours)
    {
        RangeHours = hours;
        Changed?.Invoke();
        await ReadHistory();
    }

    // These are the user's own decisions, so they may touch any session's job. Each returns whether it worked, after
    // telling the user about a problem and reading Heavy again.

    private async Task<bool> Act(string program, params string[] arguments)
    {
        string? problem = null;
        try { await Command.Run(program, arguments); } catch (HeavyException e) { problem = e.Message; }
        await ReadSnapshot();
        if (problem is not null) Tell(problem);
        return problem is null;
    }

    public void Tell(string text) => Told?.Invoke(text);

    private static string Number(long n) => n.ToString(CultureInfo.InvariantCulture);

    public async Task<bool> Approve(Job job)
    {
        var ok = await Act(installed, "approve", Number(job.Id));
        if (ok && job.State == "parked")
            Tell($"Approved, but nothing is standing by to start it. Tell {SessionNames.GetValueOrDefault(job.Session, "its session")}: “resume heavy job {job.Id}”.");
        return ok;
    }

    public Task<bool> MoveUp(Job job) => Act(installed, "bump", Number(job.Id));
    public Task<bool> Cancel(Job job) => Act(installed, "cancel", Number(job.Id), "--user-said-so");
    public Task<bool> Turn(bool on) => on ? Act(installed, "on") : Act(installed, "off", "--user-said-so");
    public Task<bool> KeepFree(int gb) => Act(installed, "reserve", $"{Number(gb)}G");

    /// <summary>Heavy won't close this emulator or lend it out any more.</summary>
    public Task<bool> Keep(string udid) => Act(installed, "sim", "keep", udid);

    /// <summary>Undoes `TurnOffUntilOpened`. If the user switched Heavy off themselves, it stays off.</summary>
    public async Task AppOpened()
    {
        try { await Command.Run(installed, ["on", "--app-opened"]); } catch (HeavyException) { } // the next reading says so
    }

    public Task<bool> TurnOffUntilOpened() => Act(installed, "off", "--until-app-opens", "--user-said-so");

    /// <summary>Adds Heavy to these agents or takes it out, and remembers the answer.</summary>
    public async Task<bool> Use(IReadOnlyList<string> keys, bool on)
    {
        if (keys.Count == 0) return true;
        var ok = await Act(installed, ["agents", on ? "on" : "off", .. keys, "--user-said-so"]);
        await ReadAgents();
        return ok;
    }

    /// <summary>Installs or updates the command from the copy that came with the app. `agents` is the user's choice;
    /// without one, only the agents already using Heavy are refreshed.</summary>
    public async Task<bool> SetUp(IReadOnlyList<string>? agents = null)
    {
        if (bundled is null || SettingUp) return false;
        SettingUp = true;
        Changed?.Invoke();
        string[] choice = agents is null ? [] : ["--agents", string.Join(',', agents), "--user-said-so"];
        var ok = await Act(bundled, ["install", .. choice]);
        await AppOpened();
        await ReadSnapshot();
        await ReadAgents();
        SettingUp = false;
        Changed?.Invoke();
        return ok;
    }

    /// <summary>The arguments for a problem report. The command leaves out names, folders, commands and chats.</summary>
    public static List<string> ReportArguments(string note, TimeSpan? around)
    {
        List<string> a = ["report", "--print", $"--note={note.Trim()}"];
        if (around is { } t) a.Add(string.Create(CultureInfo.InvariantCulture, $"--around={t.Hours:00}:{t.Minutes:00}"));
        return a;
    }

    public Task<string> Report(string note, TimeSpan? around) => Command.Run(installed, ReportArguments(note, around));
}

/// <summary>The choice of agents when Heavy is set up for the first time.</summary>
public static class SetUpChoice
{
    /// <summary>The agents to add, or null when there are none to choose from.</summary>
    public static List<string>? Answer(IReadOnlyList<Agent> agents, IReadOnlySet<string> unticked) => agents.Count == 0
        ? null : [.. agents.Where(a => a.Problem.Length == 0 && !unticked.Contains(a.Key)).Select(a => a.Key)];

    public static bool IsReady(IReadOnlyList<Agent> agents, IReadOnlySet<string> unticked) => Answer(agents, unticked) is not { Count: 0 };
}
