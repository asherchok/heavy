using System.Net;
using System.Runtime.InteropServices;

namespace Heavy.Core;

public sealed record Release(string Version, string Url);

/// <summary>What GitHub says about a release.</summary>
public sealed record Answer
{
    public required string TagName { get; init; }
    public required string HtmlUrl { get; init; }
    public required List<Asset> Assets { get; init; }
    public sealed record Asset { public required string Name { get; init; } }

    /// <summary>A release may skip this app, when only another system needed it.</summary>
    public Release? UpdateFor(string current, string processor)
    {
        var version = TagName.StartsWith('v') ? TagName[1..] : TagName;
        // The version is shown as it is and the address is opened, so take only what they can really be.
        var sound = version.All(c => char.IsAsciiLetterOrDigit(c) || ".-+".Contains(c)) && HtmlUrl.StartsWith("https://github.com/", StringComparison.Ordinal);
        return sound && Assets.Any(a => a.Name.StartsWith($"heavy-app-windows-{processor}", StringComparison.Ordinal)) && Updates.IsOlder(current, version)
            ? new(version, HtmlUrl) : null;
    }
}

/// <summary>Looks on GitHub for a newer release. It never downloads or installs anything.</summary>
public static class Updates
{
    private const string Latest = "https://api.github.com/repos/asherchok/heavy/releases/latest";

    public static string Processor => RuntimeInformation.ProcessArchitecture == Architecture.Arm64 ? "arm64" : "x86_64";

    public static bool IsOlder(string a, string than)
    {
        static List<int> Parts(string v)
        {
            var parts = v.Split('.').Select(x => int.TryParse(x, out var n) ? n : 0).ToList();
            while (parts.Count < 3) parts.Add(0);
            return parts;
        }
        var (left, right) = (Parts(a), Parts(than));
        for (var i = 0; i < Math.Min(left.Count, right.Count); i++)
            if (left[i] != right[i]) return left[i] < right[i];
        return left.Count < right.Count;
    }

    /// <summary>The newer release, or null when this one is the newest.</summary>
    public static async Task<Release?> Check()
    {
        HttpResponseMessage response;
        string text;
        try
        {
            using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(20) };
            client.DefaultRequestHeaders.UserAgent.ParseAdd("heavy-app");
            response = await client.GetAsync(Latest);
            text = await response.Content.ReadAsStringAsync();
        }
        catch (Exception e) when (e is HttpRequestException or OperationCanceledException or IOException)
        {
            throw new HeavyException("GitHub can’t be reached. Check your internet connection and try again.");
        }
        using (response)
        {
            if (response.StatusCode == HttpStatusCode.NotFound) return null; // no release yet
            if (!response.IsSuccessStatusCode) throw new HeavyException($"GitHub answered with error {(int)response.StatusCode}. Try again later.");
        }
        return Read(text).UpdateFor(Wording.Version, Processor);
    }

    public static Answer Read(string text)
    {
        try { return Json.Parse(text, Json.Default.Answer); }
        catch (HeavyException) { throw new HeavyException("GitHub sent something this app can’t read. Try again later."); }
    }
}
