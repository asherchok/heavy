using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;

namespace Heavy.Core;

/// <summary>What `heavy snapshot` prints.</summary>
public sealed record Snapshot
{
    public required double AvailableMb { get; init; }
    public required double TotalMb { get; init; }
    public required double SwapMb { get; init; }
    /// <summary>1 normal, 2 tight, 4 critical.</summary>
    public required int Pressure { get; init; }
    public required bool Enabled { get; init; }
    public string? Version { get; init; }
    public double? ReserveMb { get; init; }
    public required List<Group> Groups { get; init; }
    public required List<Job> Active { get; init; }
    public required List<Job> Recent { get; init; }
    /// <summary>Open Android emulators. Missing while an older command is installed.</summary>
    public List<Simulator>? Simulators { get; init; }

    /// <summary>Until the first reading.</summary>
    public static readonly Snapshot Empty = new()
    {
        AvailableMb = 0, TotalMb = 0, SwapMb = 0, Pressure = 1, Enabled = true, Groups = [], Active = [], Recent = [],
    };
}

public sealed record Simulator
{
    public required string Udid { get; init; }
    public required string Name { get; init; }
    public required string Os { get; init; }
    public required double Mb { get; init; }
    public required string State { get; init; }
    public required bool OpenedByHeavy { get; init; }
    /// <summary>Who has it, as a ready-made sentence.</summary>
    public required string Text { get; init; }

    /// <summary>Heavy could still close it or lend it out, so the user can claim it.</summary>
    [JsonIgnore] public bool CanKeep => OpenedByHeavy && State != "closing";
}

[JsonConverter(typeof(JsonStringEnumConverter<Kind>))]
public enum Kind
{
    [JsonStringEnumMemberName("session")] Session,
    [JsonStringEnumMemberName("ai_app")] AiApp,
    [JsonStringEnumMemberName("other")] Other,
}

public sealed record Group
{
    public required string Id { get; init; }
    public required Kind Kind { get; init; }
    public required string Name { get; init; }
    public Session? Session { get; init; }
    public required double Mb { get; init; }
    public required double JobMb { get; init; }
    public required double LooseMb { get; init; }
    public required bool SkippedHeavy { get; init; }
    public required int Count { get; init; }
    public required List<ProcessRow> Processes { get; init; }
}

public sealed record Session
{
    public required string Id { get; init; }
    public required string Name { get; init; }
    public required string Agent { get; init; }
    public required string Cwd { get; init; }
    public required string Status { get; init; }
}

public sealed record ProcessRow
{
    public required int Pid { get; init; }
    public required string Name { get; init; }
    public required double Mb { get; init; }
    public long? Job { get; init; }
}

public sealed record Job
{
    public required long Id { get; init; }
    public required string Name { get; init; }
    public required string Cwd { get; init; }
    public required string Session { get; init; }
    public required string State { get; init; }
    public required string Note { get; init; }
    public required double MemMb { get; init; }
    public required double PeakMb { get; init; }
    public required double Submitted { get; init; }
    public double? Started { get; init; }
    public double? Ended { get; init; }
    /// <summary>Windows also has codes above the largest int, such as 3221225786 for Ctrl+C.</summary>
    public long? Code { get; init; }
    public required bool Asked { get; init; }
    public required bool Approved { get; init; }
    public required bool Exclusive { get; init; }

    [JsonIgnore] public bool IsWaiting => State is "queued" or "parked";
}

/// <summary>A coding agent on this computer, as `heavy agents --json` reports it.</summary>
public sealed record Agent
{
    public required string Key { get; init; }
    public required string Name { get; init; }
    public required string Note { get; init; }
    public required string Problem { get; init; }
    public required bool On { get; init; }
    public required bool Declined { get; init; }
    public required bool Tried { get; init; }

    /// <summary>Heavy could be used here, and the user hasn't said yes or no.</summary>
    [JsonIgnore] public bool IsUndecided => !On && !Declined && Problem.Length == 0;
}

public sealed record History
{
    public required double BucketSeconds { get; init; }
    public required List<Sample> Samples { get; init; }
    public required List<Peak> Peaks { get; init; }
}

public sealed record Sample
{
    public required double Time { get; init; }
    public required double AvailableMb { get; init; }
    public required double SwapMb { get; init; }
    public required double JobsMb { get; init; }
    public required double AiMb { get; init; }
    public required double OtherMb { get; init; }
    public required int Pressure { get; init; }
}

public sealed record Peak
{
    public required string Name { get; init; }
    public required Kind Kind { get; init; }
    public required double Mb { get; init; }
    public required double Time { get; init; }
}

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.SnakeCaseLower)]
[JsonSerializable(typeof(Snapshot))]
[JsonSerializable(typeof(History))]
[JsonSerializable(typeof(List<Agent>))]
[JsonSerializable(typeof(Answer))]
[JsonSerializable(typeof(Saved))]
public sealed partial class Json : JsonSerializerContext
{
    public static T Parse<T>(string text, JsonTypeInfo<T> type)
    {
        try
        {
            return JsonSerializer.Deserialize(text, type) ?? throw new JsonException("It was empty.");
        }
        catch (JsonException e)
        {
            throw new HeavyException($"Heavy sent something this app can’t read: {e.Message}");
        }
    }
}
