using System.Text.Json;
using System.Text.Json.Serialization;

namespace Heavy.Core;

/// <summary>What quitting the app does to Heavy itself, which works without the app.</summary>
[JsonConverter(typeof(JsonStringEnumConverter<QuitChoice>))]
public enum QuitChoice
{
    [JsonStringEnumMemberName("ask")] Ask,
    [JsonStringEnumMemberName("keep_on")] KeepOn,
    [JsonStringEnumMemberName("turn_off")] TurnOff,
}

/// <summary>The only things the app itself remembers. Everything else belongs to the heavy command.</summary>
public sealed record Saved
{
    // `set`, because with `init` a value that the file leaves out would become false.
    public bool CheckForUpdates { get; set; } = true;
    public QuitChoice WhenQuitting { get; set; }
    /// <summary>The user has been told once that closing the window leaves the app beside the clock.</summary>
    public bool ToldAboutTray { get; set; }

    public static string File => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "heavy-app", "settings.json");

    public static Saved Read(string file)
    {
        try { return JsonSerializer.Deserialize(System.IO.File.ReadAllText(file), Json.Default.Saved) ?? new(); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or JsonException) { return new(); }
    }

    public void Write(string file)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(file)!);
        System.IO.File.WriteAllText(file, JsonSerializer.Serialize(this, Json.Default.Saved));
    }
}
